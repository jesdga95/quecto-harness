package agent

import (
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/jesdga95/quecto-harness/internal/config"
	"github.com/jesdga95/quecto-harness/internal/prompts"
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

// A question in a turn of a routine's conversation that no person started is
// refused and the turn carries on. Every turn is sent the same tools and
// system prompt, and one a person starts still asks.
func TestRoutineTurnAsksNobody(t *testing.T) {
	h := newHarness(t, "stream_ask.txt", "stream_plain.txt", "stream_ask.txt", "stream_plain.txt",
		"stream_ask.txt", "stream_plain.txt", "stream_ask.txt", "stream_plain.txt")
	project := h.session(t).Project
	id, err := h.engine.RunPrompt(project, "Nightly", "check the tests", config.ModeFull)
	if err != nil {
		t.Fatal(err)
	}
	s, err := h.engine.Get(id)
	if err != nil {
		t.Fatal(err)
	}
	refused := func(what string) {
		t.Helper()
		waitIdle(t, s)
		if got := toolResult(t, s.doc(), "ask_user_question"); got.Content != prompts.NotAsked() || got.Meta["error"] != true {
			t.Errorf("%s: ask_user_question answered %q, %v", what, got.Content, got.Meta)
		}
	}
	asks := func(what string) {
		t.Helper()
		if err := h.engine.Answer(waitForQuestion(t, h, id).ID, Answer{Options: []int{0}}); err != nil {
			t.Fatalf("%s: %v", what, err)
		}
		waitIdle(t, s)
	}
	refused("the routine's prompt")
	if _, err := h.engine.Resend(id, s.doc().Entries[0].Seq, nil); err != nil {
		t.Fatal(err)
	}
	asks("the prompt a person sent again")
	if _, err := h.engine.deliverFrom(s, sender{Name: "Background process"}, "exited with code 0", nil); err != nil {
		t.Fatal(err)
	}
	refused("a background notice")
	if _, err := h.engine.Send(id, "go on", nil); err != nil {
		t.Fatal(err)
	}
	asks("a message a person sent")

	first := h.replay.Body(0)
	for i := 1; i < h.replay.Count(); i++ {
		body := h.replay.Body(i)
		if !reflect.DeepEqual(body["tools"], first["tools"]) || systemOf(body) != systemOf(first) {
			t.Errorf("request %d was sent other tools or another system prompt", i)
		}
	}
}

// Messages that waited together start a person's turn when any of them is a
// person's, whatever the order.
func TestJoinedMessagesKeepThePerson(t *testing.T) {
	typed := &Steer{Text: "Go on"}
	notice := &Steer{Text: "Exited", From: sender{Name: "Background process"}}
	report := &Steer{Text: "Done", From: sender{Name: "Reviewer", Session: "s2"}}
	for _, tc := range []struct {
		name   string
		list   []*Steer
		person bool
	}{
		{"typed", []*Steer{typed, typed}, true},
		{"typed first", []*Steer{typed, notice, report}, true},
		{"typed last", []*Steer{notice, report, typed}, true},
		{"one sender", []*Steer{notice, notice}, false},
		{"several senders", []*Steer{notice, report}, false},
		{"a sender with no name", []*Steer{{Text: "Done", From: sender{Session: "s2"}}}, false},
	} {
		if got := joinSteers(tc.list).From.person(); got != tc.person {
			t.Errorf("%s: from a person = %v, want %v", tc.name, got, tc.person)
		}
	}
}

// A person who writes in a routine's turn under way is there to answer, so the
// rest of that turn asks.
func TestPersonJoinsRoutineTurn(t *testing.T) {
	h := newHarness(t, "stream_ask.txt", "stream_ask.txt", "stream_plain.txt")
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
	if sent, err := h.engine.Send(id, "ask me which one", nil); err != nil || !sent.Queued {
		t.Fatalf("send = %+v, %v, want it queued", sent, err)
	}
	release()
	q := waitForQuestion(t, h, id)
	if got := toolResult(t, s.doc(), "ask_user_question").Content; got != prompts.NotAsked() {
		t.Errorf("the question before the message was read answered %q", got)
	}
	if err := h.engine.Answer(q.ID, Answer{Options: []int{0}}); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
}

// Notices left waiting by a routine's turn that was stopped start the next one
// together, and no person started that one either.
func TestQueuedNoticesAskNobody(t *testing.T) {
	h := newHarness(t, "stream_ask.txt", "stream_ask.txt", "stream_plain.txt")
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
	for _, from := range []sender{{Name: "Background process"}, {Name: "Reviewer", Session: "s2"}} {
		if sent, err := h.engine.deliverFrom(s, from, "done", nil); err != nil || !sent.Queued {
			t.Fatalf("a message from %s = %+v, %v, want it queued", from.Name, sent, err)
		}
	}
	if _, err := h.engine.Stop(id); err != nil {
		t.Fatal(err)
	}
	release()
	if out := toolOutput(t, s, "ask_user_question"); out != prompts.NotAsked() {
		t.Errorf("ask_user_question answered %q", out)
	}
	waitIdle(t, s)
}

// Outside a routine's conversation, a turn a notice started still asks.
func TestNoticeAsksInAnOrdinaryConversation(t *testing.T) {
	h := newHarness(t, "stream_ask.txt", "stream_plain.txt", "stream_plain.txt")
	s := h.session(t)
	if _, err := h.engine.deliverFrom(s, sender{Name: "Background process"}, "exited with code 0", nil); err != nil {
		t.Fatal(err)
	}
	if err := h.engine.Answer(waitForQuestion(t, h, s.ID).ID, Answer{Options: []int{0}}); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
}
