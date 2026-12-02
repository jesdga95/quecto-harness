package agent

import (
	"path/filepath"
	"slices"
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

// A routine's run has nobody to answer a question, so it is not offered one
// and the run does not wait for an answer.
func TestRoutineRunAsksNobody(t *testing.T) {
	h := newHarness(t, "stream_ask.txt", "stream_plain.txt", "stream_plain.txt", "stream_plain.txt", "stream_plain.txt")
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
	if out := toolOutput(t, s, "ask_user_question"); out != "ask_user_question is not available in this conversation" {
		t.Errorf("ask_user_question answered %q", out)
	}
	asks := func(what string) {
		t.Helper()
		waitIdle(t, s)
		if !slices.Contains(sentTools(h.replay.Body(h.replay.Count()-1)), "ask_user_question") {
			t.Errorf("%s was not offered ask_user_question", what)
		}
	}
	first := s.doc().Entries[0].Seq
	if _, err := h.engine.Resend(id, first, nil); err != nil {
		t.Fatal(err)
	}
	asks("the prompt a person sent again")
	if _, err := h.engine.deliverFrom(s, sender{Name: "Background process"}, "exited with code 0", nil); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
	if slices.Contains(sentTools(h.replay.Body(h.replay.Count()-1)), "ask_user_question") {
		t.Error("a background notice was offered ask_user_question")
	}
	h.engine.Send(id, "go on", nil)
	asks("a message a person sent")
}

// Messages from a background process and an agent that wait for a routine's
// run, and start the next turn together, are no person's, so that turn asks
// nobody either.
func TestJoinedNoticesAskNobody(t *testing.T) {
	h := newHarness(t, "stream_error.txt", "stream_error.txt", "stream_error.txt", "stream_ask.txt", "stream_plain.txt")
	project := h.session(t).Project
	release := h.replay.hold("Alpha-12B")
	defer release()
	id, err := h.engine.RunPrompt(project, "Nightly", "check the tests", config.ModeFull)
	if err != nil {
		t.Fatal(err)
	}
	s, err := h.engine.Get(id)
	if err != nil {
		t.Fatal(err)
	}
	waitState(t, s, StateStreaming)
	for _, from := range []sender{{Name: "Background process"}, {Name: "Reviewer", Session: "sess_aaaaaaaaaaaaaaaa"}} {
		if sent, err := h.engine.deliverFrom(s, from, "done", nil); err != nil || !sent.Queued {
			t.Fatalf("a message from %s = %+v, %v, want it queued", from.Name, sent, err)
		}
	}
	release()
	waitForRequests(t, h, 4)
	waitIdle(t, s)
	if out := toolOutput(t, s, "ask_user_question"); out != "ask_user_question is not available in this conversation" {
		t.Errorf("ask_user_question answered %q", out)
	}
}
