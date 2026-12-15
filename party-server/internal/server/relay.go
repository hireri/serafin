package server

import (
	_ "embed"
	"encoding/json"
	"net/http"
	"regexp"
	"strings"
	"sync"
	"time"

	"github.com/gorilla/websocket"
)

//go:embed icon.png
var serafinIconPNG []byte

//go:embed og-party.png
var serafinOGPartyPNG []byte

// The relay stores nothing and logs nothing: it only forwards opaque
// end-to-end encrypted blobs between a user's own devices.
const (
	relayMaxPeers       = 16
	relayMaxRooms       = 2000
	relayMaxMsg         = 2 << 20 // 2 MiB
	relayMaxQueuedBytes = 4 << 20 // 4 MiB per peer
	relayPing           = 30 * time.Second
	relayReadWait       = 75 * time.Second
	relaySendQueue      = 16
	relayRateWindow     = 5 * time.Second
	relayMaxMsgsPerWin  = 60
)

var relayRoomRe = regexp.MustCompile(`^[0-9a-f]{64}$`)

type relayPeer struct {
	conn            *websocket.Conn
	send            chan []byte
	mu              sync.Mutex
	queuedBytes     int
	closed          bool
	rateWindowStart time.Time
	rateMsgCount    int
}

func (p *relayPeer) allowMessage(now time.Time) bool {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.rateWindowStart.IsZero() || now.Sub(p.rateWindowStart) >= relayRateWindow {
		p.rateWindowStart = now
		p.rateMsgCount = 0
	}
	if p.rateMsgCount >= relayMaxMsgsPerWin {
		return false
	}
	p.rateMsgCount++
	return true
}

func (p *relayPeer) enqueue(msg []byte) bool {
	p.mu.Lock()
	if p.closed || p.queuedBytes+len(msg) > relayMaxQueuedBytes {
		p.closed = true
		p.mu.Unlock()
		return false
	}
	select {
	case p.send <- msg:
		p.queuedBytes += len(msg)
		p.mu.Unlock()
		return true
	default:
		p.closed = true
		p.mu.Unlock()
		return false
	}
}

func (p *relayPeer) markClosed() {
	p.mu.Lock()
	p.closed = true
	p.mu.Unlock()
}

type relayHub struct {
	mu    sync.Mutex
	rooms map[string]map[*relayPeer]struct{}
}

func (h *relayHub) roomLimitReached(room string) bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	if _, exists := h.rooms[room]; exists {
		return false
	}
	return len(h.rooms) >= relayMaxRooms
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
		if len(h.rooms) >= relayMaxRooms {
			return false
		}
		peers = make(map[*relayPeer]struct{})
		h.rooms[room] = peers
	}
	peers[p] = struct{}{}
	return true
}

func (h *relayHub) leave(room string, p *relayPeer) {
	p.markClosed()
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
	roomPeers := h.rooms[room]
	peers := make([]*relayPeer, 0, len(roomPeers))
	for p := range roomPeers {
		if p != from {
			peers = append(peers, p)
		}
	}
	h.mu.Unlock()

	for _, p := range peers {
		if !p.enqueue(msg) {
			// Slow receiver: drop it; its writer exits and the read loop ends.
			_ = p.conn.Close()
		}
	}
}

func (h *relayHub) closeAll() {
	h.mu.Lock()
	var conns []*websocket.Conn
	for _, peers := range h.rooms {
		for p := range peers {
			p.markClosed()
			if p.conn != nil {
				conns = append(conns, p.conn)
			}
		}
	}
	h.mu.Unlock()

	for _, conn := range conns {
		_ = conn.Close()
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
	source := requestSource(r)
	if !s.acquireSource(source) {
		http.Error(w, "too many connections", http.StatusTooManyRequests)
		return
	}
	defer s.releaseSource(source)
	if !s.tryAcquireConnectionSlot() {
		http.Error(w, "server at connection capacity", http.StatusServiceUnavailable)
		return
	}
	defer s.releaseConnectionSlot()
	if s.relay.roomLimitReached(room) {
		http.Error(w, "relay at room capacity", http.StatusServiceUnavailable)
		return
	}

	conn, err := s.upgrader.Upgrade(w, r, nil)
	if err != nil {
		return
	}
	defer conn.Close()

	s.mu.Lock()
	if s.shuttingDown.Load() {
		s.mu.Unlock()
		return
	}
	s.pumps.Add(1)
	s.mu.Unlock()
	defer s.pumps.Done()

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
	writerDone := make(chan struct{})
	defer func() {
		close(done)
		_ = conn.Close()
		<-writerDone
	}()
	// Sole writer for conn (control pings included).
	go func() {
		defer close(writerDone)
		t := time.NewTicker(relayPing)
		defer t.Stop()
		for {
			select {
			case <-done:
				return
			case <-s.stop:
				_ = conn.SetWriteDeadline(time.Now().Add(WriteTimeout))
				_ = conn.WriteMessage(websocket.CloseMessage,
					websocket.FormatCloseMessage(websocket.CloseServiceRestart, "server restarting"))
				_ = conn.Close()
				return
			case msg := <-p.send:
				p.mu.Lock()
				p.queuedBytes -= len(msg)
				p.mu.Unlock()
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
			if !p.allowMessage(time.Now()) {
				continue
			}
			s.relay.forward(room, p, msg)
		}
	}
}

func serveStaticHTML(w http.ResponseWriter, body string) {
	h := w.Header()
	h.Set("Content-Type", "text/html; charset=utf-8")
	h.Set("Cache-Control", "no-store")
	h.Set("Referrer-Policy", "no-referrer")
	h.Set("Content-Security-Policy", "default-src 'none'; img-src 'self'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'")
	h.Set("X-Frame-Options", "DENY")
	_, _ = w.Write([]byte(body))
}

func (s *Server) handleIcon(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Content-Type", "image/png")
	w.Header().Set("Cache-Control", "public, max-age=86400")
	_, _ = w.Write(serafinIconPNG)
}

func (s *Server) handleOGParty(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Content-Type", "image/png")
	w.Header().Set("Cache-Control", "public, max-age=86400")
	_, _ = w.Write(serafinOGPartyPNG)
}

func (s *Server) handlePair(w http.ResponseWriter, r *http.Request) {
	serveStaticHTML(w, pairHTML)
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
if(/^([A-Za-z0-9_-]{22}|[0-9a-f]{64})$/.test(h)){
document.getElementById("ok").hidden=false;
document.getElementById("code").textContent=h;
var u=/Android/i.test(navigator.userAgent)?"intent://pair/"+h+"#Intent;scheme=serafin;package=fish.aveline.serafin;end":"serafin://pair/"+h;
document.getElementById("open").href=u;
location.href=u;
var b=document.getElementById("copy");
b.onclick=function(){navigator.clipboard.writeText(h).then(function(){b.textContent="Copied"},function(){b.textContent="Copy failed - select the code"})};
}else document.getElementById("bad").hidden=false;
</script></main></body></html>
`

func (s *Server) handleJoin(w http.ResponseWriter, r *http.Request) {
	serveStaticHTML(w, joinHTML)
}

const defaultAndroidAppLinkFingerprint = "9D:63:34:3E:0C:BA:7C:56:F3:0C:AB:EA:39:6D:EB:18:F4:5A:3C:6E:1E:26:80:FB:3C:18:DB:76:54:02:E8:DC"

func assetLinksHandler(pkg, rawFingerprints string) http.HandlerFunc {
	if pkg == "" {
		pkg = "fish.aveline.serafin"
	}
	if rawFingerprints == "" {
		rawFingerprints = defaultAndroidAppLinkFingerprint
	}
	var fps []string
	if !strings.EqualFold(strings.TrimSpace(rawFingerprints), "none") {
		for _, fp := range strings.Split(rawFingerprints, ",") {
			if fp = strings.TrimSpace(fp); fp != "" {
				fps = append(fps, fp)
			}
		}
	}
	var body []byte
	if len(fps) > 0 {
		type target struct {
			Namespace              string   `json:"namespace"`
			PackageName            string   `json:"package_name"`
			SHA256CertFingerprints []string `json:"sha256_cert_fingerprints"`
		}
		type stmt struct {
			Relation []string `json:"relation"`
			Target   target   `json:"target"`
		}
		body, _ = json.Marshal([]stmt{{
			Relation: []string{"delegate_permission/common.handle_all_urls"},
			Target: target{
				Namespace:              "android_app",
				PackageName:            pkg,
				SHA256CertFingerprints: fps,
			},
		}})
	}
	return func(w http.ResponseWriter, r *http.Request) {
		if len(body) == 0 {
			http.NotFound(w, r)
			return
		}
		w.Header().Set("Content-Type", "application/json; charset=utf-8")
		w.Header().Set("Cache-Control", "public, max-age=3600")
		_, _ = w.Write(body)
	}
}

const joinHTML = `<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="referrer" content="no-referrer">
<meta name="theme-color" content="#18181b">
<meta property="og:type" content="website">
<meta property="og:site_name" content="Serafin">
<meta property="og:title" content="Listening Party">
<meta property="og:description" content="Tap to join and listen together.">
<meta property="og:url" content="https://party.aveline.fish/join">
<meta name="twitter:card" content="summary">
<meta name="twitter:title" content="Listening Party">
<meta name="twitter:description" content="Tap to join and listen together.">
<link rel="icon" type="image/png" href="/icon.png">
<title>Listening Party - Serafin</title>
<style>
body{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#111;color:#eee;font:16px/1.5 system-ui,sans-serif}
main{max-width:30rem;padding:1.5rem;text-align:center}
img.logo{width:56px;height:56px;margin-bottom:1.25rem}
a.btn,button{display:block;width:100%;box-sizing:border-box;padding:1rem;margin:1rem 0;border:0;border-radius:.75rem;font:inherit;font-weight:600;text-decoration:none;cursor:pointer}
a.btn{background:#e8e8e8;color:#111;font-size:1.25rem}
button{background:#2a2a2a;color:#eee}
p{color:#aaa}
</style></head><body><main>
<img class="logo" src="/icon.png" alt="Serafin" width="56" height="56">
<div id="ok" hidden>
<a class="btn" id="open" href="#">Join the party in Serafin</a>
<button id="copy">Copy invite link</button>
<p>On a computer? Paste this link in Serafin&rsquo;s party panel.</p>
</div>
<p id="bad" hidden>This link is incomplete &mdash; ask for a new invite.</p>
<script>
var h=location.hash.slice(1);
if(/^([A-Za-z0-9_-]{22}|[0-9a-f]{64})$/.test(h)){
document.getElementById("ok").hidden=false;
var u=/Android/i.test(navigator.userAgent)?"intent://join/"+h+"#Intent;scheme=serafin;package=fish.aveline.serafin;end":"serafin://join/"+h;
document.getElementById("open").href=u;
location.href=u;
var b=document.getElementById("copy");
b.onclick=function(){navigator.clipboard.writeText(location.href).then(function(){b.textContent="Copied"},function(){b.textContent="Copy failed"})};
}else document.getElementById("bad").hidden=false;
</script></main></body></html>
`
