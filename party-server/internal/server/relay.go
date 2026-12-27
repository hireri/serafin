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

// Android opens the link in Serafin by itself when it is installed, so whoever sees this page mostly doesn't have it yet.
// The attempt to open it falls back to this same page with ?get, or Chrome would go to the Play Store.
// The {{words}} are filled in by linkPage.
const linkHTML = `<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="referrer" content="no-referrer">
<meta name="theme-color" content="#0e0f13" media="(prefers-color-scheme:dark)">
<meta name="theme-color" content="#f7f7f9" media="(prefers-color-scheme:light)">
{{head}}<link rel="icon" type="image/png" href="/icon.png">
<title>{{title}} - Serafin</title>
<style>
:root{color-scheme:dark light;--bg:#0e0f13;--s:#212329;--tx:#f3f2f0;--tm:#989ca6;--ax:#8fb4ff;--on:#0d1a33}
@media(prefers-color-scheme:light){:root{--bg:#f7f7f9;--s:#e2e4e9;--tx:#17181c;--tm:#5c616c;--ax:#2f62c9;--on:#fff}}
[hidden]{display:none!important}
body{margin:0;min-height:100vh;min-height:100dvh;display:flex;align-items:center;justify-content:center;background:var(--bg);color:var(--tx);font:16px/1.5 system-ui,sans-serif}
main{width:100%;max-width:22rem;padding:1.5rem;text-align:center}
img{width:112px;height:112px}
@media(prefers-color-scheme:light){img{filter:brightness(0)}}
h1{margin:1.5rem 0 2rem;font-size:1.75rem;line-height:1.2;text-wrap:balance}
a,button{display:block;width:100%;box-sizing:border-box;padding:.9rem;border:0;border-radius:2rem;background:none;color:var(--tm);font:inherit;font-weight:600;text-decoration:none;cursor:pointer}
.go{background:var(--ax);color:var(--on)}
:focus-visible{outline:2px solid var(--ax);outline-offset:2px}
code{display:block;margin:.5rem 0;padding:.75rem;background:var(--s);border-radius:.75rem;word-break:break-all;font:14px ui-monospace,monospace;user-select:all}
p{margin:1rem 0 0;color:var(--tm);font-size:.9rem}
</style></head><body><main>
<img src="/icon.png" alt="">
<h1 id="title">Get Serafin</h1>
<a class="go" id="get" href="https://github.com/hireri/serafin/releases/latest">Get Serafin</a>
<a id="open" href="#" hidden>{{have}}</a>
<button id="copy" hidden>{{copy}}</button>
<code id="code" hidden></code>
<p id="note">{{bad}}</p>
<script>
var $=function(i){return document.getElementById(i)},h=location.hash.slice(1),ua=navigator.userAgent;
var android=/Android/i.test(ua),ios=/iPhone|iPad|iPod/i.test(ua);
if(android)$("title").textContent="{{phone}}";
if(ios){
$("title").textContent="Serafin isn't on iPhone";
$("get").hidden=true;
$("note").textContent="It runs on Android, Windows and Linux.";
}else if(/^([A-Za-z0-9_-]{22}|[0-9a-f]{64})$/.test(h)){
var back=location.origin+"/{{kind}}?get#"+h;
var u=android?"intent://{{kind}}/"+h+"#Intent;scheme=serafin;package=fish.aveline.serafin;S.browser_fallback_url="+encodeURIComponent(back)+";end":"serafin://{{kind}}/"+h;
$("open").href=u;
$("open").hidden=false;
if(android)$("note").textContent="{{after}}";
else{
$("title").textContent="{{pc}}";
$("open").textContent="{{open}}";
$("open").className="go";
$("get").className="";
$("get").textContent="I don't have it yet";
$("get").before($("open"));
$("copy").hidden=false;
$("note").textContent="{{paste}}";
}
$("copy").onclick=function(){
var c={{copied}};
navigator.clipboard.writeText(c).then(function(){$("copy").textContent="Copied"},function(){$("code").textContent=c;$("code").hidden=false});
};
if(location.search!=="?get")location.href=u;
}
</script></main></body></html>
`

func linkPage(words ...string) string {
	return strings.NewReplacer(words...).Replace(linkHTML)
}

var pairHTML = linkPage(
	"{{kind}}", "pair", "{{head}}", "", "{{title}}", "Link device",
	"{{phone}}", "Get Serafin on your phone", "{{have}}", "I have it, open it", "{{after}}", "Once it's installed, scan the code again.",
	"{{pc}}", "Link this computer", "{{open}}", "Open Serafin", "{{copy}}", "Copy the code", "{{copied}}", "h",
	"{{paste}}", "Didn't open? Copy the code and paste it in Serafin's settings, under Sync across devices.",
	"{{bad}}", "This link is incomplete. Scan the code again.",
)

var joinHTML = linkPage(
	"{{kind}}", "join", "{{head}}", joinPreview, "{{title}}", "Listening Party",
	"{{phone}}", "Get Serafin to join the party", "{{have}}", "I have it, join", "{{after}}", "Once it's installed, open the invite again.",
	"{{pc}}", "Join the listening party", "{{open}}", "Join the party in Serafin", "{{copy}}", "Copy invite link", "{{copied}}", `location.origin+"/join#"+h`,
	"{{paste}}", "Didn't open? Copy the link and paste it in Serafin's party panel.",
	"{{bad}}", "This link is incomplete. Ask for a new invite.",
)

// What chat apps show for an invite.
const joinPreview = `<meta property="og:type" content="website">
<meta property="og:site_name" content="Serafin">
<meta property="og:title" content="Listening Party">
<meta property="og:description" content="Tap to join and listen together.">
<meta property="og:url" content="https://party.aveline.fish/join">
<meta name="twitter:card" content="summary">
<meta name="twitter:title" content="Listening Party">
<meta name="twitter:description" content="Tap to join and listen together.">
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
