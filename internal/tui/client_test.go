package tui

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestClientSendsTheBearerToken(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer secret" {
			http.Error(w, "no", http.StatusUnauthorized)
			return
		}
		w.Write([]byte(`{"projects":[]}`))
	}))
	defer srv.Close()
	c := NewClient(srv.URL, "secret")
	if _, err := c.State(context.Background()); err != nil {
		t.Fatalf("state: %v", err)
	}
}

func TestClientReportsUnauthorized(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Error(w, `{"error":"Not authorized: open the URL"}`, http.StatusUnauthorized)
	}))
	defer srv.Close()
	_, err := NewClient(srv.URL, "wrong").State(context.Background())
	api, ok := err.(*APIError)
	if !ok || api.Status != http.StatusUnauthorized {
		t.Fatalf("err is %v", err)
	}
	if !strings.HasPrefix(api.Message, "Not authorized") {
		t.Fatalf("message is %q", api.Message)
	}
}

func TestEventsCarriesTheFromMark(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Query().Get("session") != "s1" || r.Header.Get("Last-Event-ID") != "41" {
			http.Error(w, "no", http.StatusBadRequest)
			return
		}
		w.Header().Set("Content-Type", "text/event-stream")
		w.Write([]byte("id: 42\nevent: done\ndata: {}\n\n"))
	}))
	defer srv.Close()
	body, err := NewClient(srv.URL, "t").Events(context.Background(), "s1", 41)
	if err != nil {
		t.Fatalf("events: %v", err)
	}
	defer body.Close()
	raw, err := io.ReadAll(body)
	if err != nil {
		t.Fatalf("read: %v", err)
	}
	if !strings.Contains(string(raw), "event: done") {
		t.Fatalf("body is %q", raw)
	}
}
