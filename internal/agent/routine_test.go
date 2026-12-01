package agent

import (
	"path/filepath"
	"strings"
	"testing"

	"github.com/jesdga95/quecto-harness/internal/config"
	"github.com/jesdga95/quecto-harness/internal/routines"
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

// withRoutines gives the engine a routine store in the test's own directory.
func withRoutines(t *testing.T, h *harness) *routines.Store {
	t.Helper()
	r, err := routines.Open(filepath.Join(t.TempDir(), "routines.json"))
	if err != nil {
		t.Fatal(err)
	}
	h.engine.SetRoutines(r)
	return r
}

// An ordinary conversation in full auto saves the routine it proposes.
func TestScheduleSavesFromAConversation(t *testing.T) {
	h := newHarness(t, "stream_schedule.txt", "stream_plain.txt", "stream_plain.txt")
	store := withRoutines(t, h)
	h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeFull })
	s := h.session(t)
	if _, err := h.engine.Send(s.ID, "check the tests every night", nil); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
	if out := toolOutput(t, s, "schedule"); !strings.HasPrefix(out, "routine saved") {
		t.Errorf("schedule answered %q", out)
	}
	if n := len(store.List()); n != 1 {
		t.Errorf("%d routines saved, want 1", n)
	}
}

// A routine's run is not sent schedule, so a call to it is answered and
// saves nothing, even in full auto.
func TestRoutineRunCannotSchedule(t *testing.T) {
	h := newHarness(t, "stream_schedule.txt", "stream_plain.txt")
	store := withRoutines(t, h)
	project := h.session(t).Project
	id, err := h.engine.RunPrompt(project, "Nightly", "check the tests", config.ModeFull)
	if err != nil {
		t.Fatal(err)
	}
	s, err := h.engine.Get(id)
	if err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
	if out := toolOutput(t, s, "schedule"); out != "schedule is not available in this conversation" {
		t.Errorf("schedule answered %q", out)
	}
	if n := len(store.List()); n != 0 {
		t.Errorf("a routine's run saved %d routines", n)
	}
}
