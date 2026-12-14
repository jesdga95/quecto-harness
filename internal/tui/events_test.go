package tui

import (
	"strings"
	"testing"
)

func TestReadFramesKeepsOrderAndSeq(t *testing.T) {
	body := strings.Join([]string{
		"id: 4",
		"event: delta",
		`data: {"text":"hello"}`,
		"",
		"id: 5",
		"event: done",
		`data: {}`,
		"",
	}, "\n")
	var got []Event
	if !readFrames(strings.NewReader(body), func(e Event) bool {
		got = append(got, e)
		return true
	}) {
		t.Fatal("the stream stopped early")
	}
	if len(got) != 2 {
		t.Fatalf("got %d events, want 2", len(got))
	}
	if got[0].Type != "delta" || got[0].Seq != 4 || string(got[0].Data) != `{"text":"hello"}` {
		t.Fatalf("first frame is %+v", got[0])
	}
	if got[1].Type != "done" || got[1].Seq != 5 {
		t.Fatalf("second frame is %+v", got[1])
	}
}

func TestReadFramesStopsOnResync(t *testing.T) {
	body := "id: 9\nevent: resync\ndata: {}\n\nid: 10\nevent: delta\ndata: {\"text\":\"x\"}\n\n"
	var got []Event
	readFrames(strings.NewReader(body), func(e Event) bool {
		got = append(got, e)
		return e.Type != "resync"
	})
	if len(got) != 1 || got[0].Type != "resync" {
		t.Fatalf("got %+v, want the resync alone", got)
	}
}

func TestReadFramesIgnoresCommentsAndCRLF(t *testing.T) {
	body := ": keepalive\r\nid: 2\r\nevent: status\r\ndata: {\"status\":\"idle\"}\r\n\r\n"
	var got []Event
	readFrames(strings.NewReader(body), func(e Event) bool {
		got = append(got, e)
		return true
	})
	if len(got) != 1 || got[0].Type != "status" || got[0].Seq != 2 {
		t.Fatalf("got %+v", got)
	}
}

func TestBackoffIsBounded(t *testing.T) {
	if len(backoff) == 0 {
		t.Fatal("no reconnect waits")
	}
	for _, d := range backoff {
		if d <= 0 {
			t.Fatalf("wait %v is not positive", d)
		}
	}
}
