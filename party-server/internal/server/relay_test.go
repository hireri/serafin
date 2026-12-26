package server

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func TestRelayForwardsWithinRoomOnly(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(testServer().handleRelay))
	t.Cleanup(srv.Close)
	url := "ws" + strings.TrimPrefix(srv.URL, "http") + "?room="
	roomA, roomB := strings.Repeat("a", 64), strings.Repeat("b", 64)

	dial := func(room string) *websocket.Conn {
		c, _, err := websocket.DefaultDialer.Dial(url+room, nil)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { c.Close() })
		return c
	}
	a, b, other := dial(roomA), dial(roomA), dial(roomB)
	time.Sleep(50 * time.Millisecond) // let the server register all peers

	if err := a.WriteMessage(websocket.BinaryMessage, []byte("blob")); err != nil {
		t.Fatal(err)
	}
	b.SetReadDeadline(time.Now().Add(2 * time.Second))
	if typ, msg, err := b.ReadMessage(); err != nil || typ != websocket.BinaryMessage || string(msg) != "blob" {
		t.Fatalf("B got %v %q %v", typ, msg, err)
	}
	for name, c := range map[string]*websocket.Conn{"sender": a, "other room": other} {
		c.SetReadDeadline(time.Now().Add(200 * time.Millisecond))
		if _, msg, err := c.ReadMessage(); err == nil {
			t.Fatalf("%s received %q", name, msg)
		}
	}

	resp, err := http.Get(srv.URL + "?room=nothex")
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusBadRequest {
		t.Fatalf("bad room status = %d", resp.StatusCode)
	}
}

func TestJoinPageIsNotCached(t *testing.T) {
	rec := httptest.NewRecorder()
	testServer().handleJoin(rec, httptest.NewRequest("GET", "/join", nil))
	if rec.Code != http.StatusOK || rec.Header().Get("Cache-Control") != "no-store" || !strings.Contains(rec.Body.String(), "Join the party in Serafin") {
		t.Fatalf("join page: %d %v", rec.Code, rec.Header())
	}
}

func TestLinkPagesLeadToTheReleaseWithoutTheApp(t *testing.T) {
	for kind, page := range map[string]string{"pair": pairHTML, "join": joinHTML} {
		for _, want := range []string{"https://github.com/hireri/serafin/releases/latest", "S.browser_fallback_url=", "/" + kind + "?get#", "serafin://" + kind + "/"} {
			if !strings.Contains(page, want) {
				t.Errorf("%s page lacks %q", kind, want)
			}
		}
		if strings.Contains(page, "{{") {
			t.Errorf("%s page has a word left to fill in", kind)
		}
	}
}
