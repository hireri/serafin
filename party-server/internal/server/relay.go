package server

import (
	"net/http"
	"regexp"
	"sync"
	"time"

	"github.com/gorilla/websocket"
)

// The relay stores nothing and logs nothing: it only forwards opaque
// end-to-end encrypted blobs between a user's own devices.
const (
	relayMaxPeers  = 16
	relayMaxMsg    = 16 << 20
	relayPing      = 30 * time.Second
	relayReadWait  = 75 * time.Second
	relaySendQueue = 16
)

var relayRoomRe = regexp.MustCompile(`^[0-9a-f]{64}$`)

type relayPeer struct {
	conn *websocket.Conn
	send chan []byte
}

type relayHub struct {
	mu    sync.Mutex
	rooms map[string]map[*relayPeer]struct{}
}

func (h *relayHub) join(room string, p *relayPeer) bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.rooms == nil {
		h.rooms = make(map[string]map[*relayPeer]struct{})
	}
	peers := h.rooms[room]
	if len(peers) >= relayMaxPeers {
		return false
	}
	if peers == nil {
		peers = make(map[*relayPeer]struct{})
		h.rooms[room] = peers
	}
	peers[p] = struct{}{}
	return true
}

func (h *relayHub) leave(room string, p *relayPeer) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if peers := h.rooms[room]; peers != nil {
		delete(peers, p)
		if len(peers) == 0 {
			delete(h.rooms, room)
		}
	}
}

func (h *relayHub) forward(room string, from *relayPeer, msg []byte) {
	h.mu.Lock()
	defer h.mu.Unlock()
	for p := range h.rooms[room] {
		if p == from {
			continue
		}
		select {
		case p.send <- msg:
		default:
			// Slow receiver: drop it; its writer exits and the read loop ends.
			p.conn.Close()
		}
	}
}

func (s *Server) handleRelay(w http.ResponseWriter, r *http.Request) {
	room := r.URL.Query().Get("room")
	if !relayRoomRe.MatchString(room) {
		http.Error(w, "bad room", http.StatusBadRequest)
		return
	}
	if s.shuttingDown.Load() {
		http.Error(w, "server restarting", http.StatusServiceUnavailable)
		return
	}
	if s.policy().resolve(r.Header.Get("User-Agent")) == uaBlock {
		http.Error(w, "forbidden", http.StatusForbidden)
		return
	}
	conn, err := s.upgrader.Upgrade(w, r, nil)
	if err != nil {
		return
	}
	defer conn.Close()
	p := &relayPeer{conn: conn, send: make(chan []byte, relaySendQueue)}
	if !s.relay.join(room, p) {
		_ = conn.WriteControl(websocket.CloseMessage,
			websocket.FormatCloseMessage(websocket.ClosePolicyViolation, "room full"),
			time.Now().Add(time.Second))
		return
	}
	defer s.relay.leave(room, p)

	conn.SetReadLimit(relayMaxMsg)
	_ = conn.SetReadDeadline(time.Now().Add(relayReadWait))
	conn.SetPongHandler(func(string) error {
		return conn.SetReadDeadline(time.Now().Add(relayReadWait))
	})

	done := make(chan struct{})
	defer close(done)
	// Sole writer for conn (control pings included).
	go func() {
		t := time.NewTicker(relayPing)
		defer t.Stop()
		for {
			select {
			case <-done:
				return
			case msg := <-p.send:
				_ = conn.SetWriteDeadline(time.Now().Add(WriteTimeout))
				if conn.WriteMessage(websocket.BinaryMessage, msg) != nil {
					conn.Close()
					return
				}
			case <-t.C:
				_ = conn.SetWriteDeadline(time.Now().Add(WriteTimeout))
				if conn.WriteMessage(websocket.PingMessage, nil) != nil {
					conn.Close()
					return
				}
			}
		}
	}()

	for {
		typ, msg, err := conn.ReadMessage()
		if err != nil {
			return
		}
		if typ == websocket.BinaryMessage {
			s.relay.forward(room, p, msg)
		}
	}
}

func (s *Server) handlePair(w http.ResponseWriter, r *http.Request) {
	h := w.Header()
	h.Set("Content-Type", "text/html; charset=utf-8")
	h.Set("Cache-Control", "no-store")
	h.Set("Referrer-Policy", "no-referrer")
	_, _ = w.Write([]byte(pairHTML))
}

const pairHTML = `<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="referrer" content="no-referrer">
<title>Link device - Serafin</title>
<style>
body{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#111;color:#eee;font:16px/1.5 system-ui,sans-serif}
main{max-width:30rem;padding:1.5rem;text-align:center}
a.btn,button{display:block;width:100%;box-sizing:border-box;padding:1rem;margin:1rem 0;border:0;border-radius:.75rem;font:inherit;font-weight:600;text-decoration:none;cursor:pointer}
a.btn{background:#e8e8e8;color:#111;font-size:1.25rem}
button{background:#2a2a2a;color:#eee}
code{display:block;padding:.75rem;background:#1c1c1c;border-radius:.5rem;word-break:break-all;font:14px ui-monospace,monospace;user-select:all}
p{color:#aaa}
</style></head><body><main>
<div id="ok" hidden>
<a class="btn" id="open" href="#">Open in Serafin</a>
<code id="code"></code>
<button id="copy">Copy code</button>
<p>On a computer? Paste this code in Serafin &rarr; Settings &rarr; Privacy &amp; history &rarr; Linked devices.</p>
</div>
<p id="bad" hidden>This link is incomplete &mdash; scan the code again.</p>
<script>
var h=location.hash.slice(1);
if(/^[0-9a-f]{64}$/.test(h)){
document.getElementById("ok").hidden=false;
document.getElementById("code").textContent=h;
document.getElementById("open").href="intent://pair/"+h+"#Intent;scheme=serafin;package=fish.aveline.serafin;end";
var b=document.getElementById("copy");
b.onclick=function(){navigator.clipboard.writeText(h).then(function(){b.textContent="Copied"},function(){b.textContent="Copy failed - select the code"})};
}else document.getElementById("bad").hidden=false;
</script></main></body></html>
`

func (s *Server) handleJoin(w http.ResponseWriter, r *http.Request) {
	h := w.Header()
	h.Set("Content-Type", "text/html; charset=utf-8")
	h.Set("Cache-Control", "no-store")
	h.Set("Referrer-Policy", "no-referrer")
	_, _ = w.Write([]byte(joinHTML))
}

const joinHTML = `<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="referrer" content="no-referrer">
<title>Join the party - Serafin</title>
<style>
body{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#111;color:#eee;font:16px/1.5 system-ui,sans-serif}
main{max-width:30rem;padding:1.5rem;text-align:center}
a.btn,button{display:block;width:100%;box-sizing:border-box;padding:1rem;margin:1rem 0;border:0;border-radius:.75rem;font:inherit;font-weight:600;text-decoration:none;cursor:pointer}
a.btn{background:#e8e8e8;color:#111;font-size:1.25rem}
button{background:#2a2a2a;color:#eee}
p{color:#aaa}
</style></head><body><main>
<div id="ok" hidden>
<a class="btn" id="open" href="#">Join the party in Serafin</a>
<button id="copy">Copy invite link</button>
<p>On a computer? Paste this link in Serafin&rsquo;s party panel.</p>
</div>
<p id="bad" hidden>This link is incomplete &mdash; ask for a new invite.</p>
<script>
var h=location.hash.slice(1);
if(/^[0-9a-f]{64}$/.test(h)){
document.getElementById("ok").hidden=false;
document.getElementById("open").href="intent://join/"+h+"#Intent;scheme=serafin;package=fish.aveline.serafin;end";
var b=document.getElementById("copy");
b.onclick=function(){navigator.clipboard.writeText(location.href).then(function(){b.textContent="Copied"},function(){b.textContent="Copy failed"})};
}else document.getElementById("bad").hidden=false;
</script></main></body></html>
`
