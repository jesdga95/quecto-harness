package agent

import (
	"testing"

	"github.com/jesdga95/quecto-harness/internal/config"
)

// A routine's run is an ordinary conversation that keeps its permission mode.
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
	if doc.Title != "Nightly" || doc.RoutineMode != config.ModeAsk || len(doc.Entries) < 2 || doc.Entries[0].From != "" {
		t.Fatalf("session = %q %q, %d entries", doc.Title, doc.RoutineMode, len(doc.Entries))
	}
}

// Only a routine's conversation takes a mode of its own.
func TestSetRoutineMode(t *testing.T) {
	h := newHarness(t, "stream_plain.txt")
	plain := h.session(t)
	if h.engine.SetRoutineMode(plain.ID, config.ModeFull) == nil {
		t.Error("an ordinary conversation took its own mode")
	}
	id, err := h.engine.RunPrompt(plain.Project, "Nightly", "what is in this project", config.ModeFull)
	if err != nil {
		t.Fatal(err)
	}
	s, err := h.engine.Get(id)
	if err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
	if err := h.engine.SetRoutineMode(id, config.ModeAsk); err != nil {
		t.Fatal(err)
	}
	if got := s.doc().RoutineMode; got != config.ModeAsk {
		t.Errorf("mode = %q", got)
	}
}
