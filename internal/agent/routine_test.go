package agent

import (
	"testing"

	"github.com/jesdga95/quecto-harness/internal/config"
)

func TestLimitMode(t *testing.T) {
	ask, list, full := config.ModeAsk, config.ModeAllowlist, config.ModeFull
	for _, tc := range []struct{ mode, limit, want config.Mode }{
		{full, "", full}, {full, ask, ask}, {full, list, list},
		{list, ask, ask}, {ask, list, ask}, {list, list, list},
	} {
		if got := limitMode(tc.mode, tc.limit); got != tc.want {
			t.Errorf("limitMode(%s, %s) = %s, want %s", tc.mode, tc.limit, got, tc.want)
		}
	}
}

// A routine's run is an ordinary conversation that keeps its permission cap.
func TestRunPrompt(t *testing.T) {
	h := newHarness(t, "stream_plain.txt")
	project := h.session(t).Project
	id, err := h.engine.RunPrompt(project, "Nightly", "what is in this project", config.ModeAsk)
	if err != nil {
		t.Fatal(err)
	}
	s, err := h.engine.Get(id)
	if err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
	doc := s.doc()
	if doc.Title != "Nightly" || doc.Limit != config.ModeAsk || len(doc.Entries) < 2 || doc.Entries[0].From != "" {
		t.Fatalf("session = %q %q, %d entries", doc.Title, doc.Limit, len(doc.Entries))
	}
}
