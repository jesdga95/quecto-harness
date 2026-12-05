package agent

import (
	"slices"
	"strings"
	"testing"

	"github.com/jesdga95/quecto-harness/internal/config"
	"github.com/jesdga95/quecto-harness/internal/llm"
	"github.com/jesdga95/quecto-harness/internal/perms"
)

// A conversation holds the notes it loaded until they are loaded again, and a
// subagent gets none.
func TestLoadMemory(t *testing.T) {
	e := newHarness(t).engine
	if err := e.cfg.Remember("one"); err != nil {
		t.Fatal(err)
	}
	s, child := &Session{}, &Session{Parent: "p"}
	e.loadMemory(s)
	e.loadMemory(child)
	if !slices.Equal(s.Memory, []string{"one"}) || child.Memory != nil {
		t.Fatalf("memory = %q, child %q", s.Memory, child.Memory)
	}
	if got := s.doc().Memory; !slices.Equal(got, s.Memory) {
		t.Fatalf("saved = %q", got)
	}
}

func TestRememberReplacesNoteWithOneDecision(t *testing.T) {
	const old, note = "Answer in English", "Answer in Spanish"
	for _, decision := range []perms.DecisionKind{perms.DecideOnce, perms.DecideDeny} {
		t.Run(string(decision), func(t *testing.T) {
			h := newHarness(t, "stream_remember.txt", "stream_plain.txt")
			h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeAsk })
			for i, frame := range h.replay.scripts[0] {
				h.replay.scripts[0][i] = strings.Replace(frame, `{\"note\":`, `{\"replace\":\"Answer in English\",\"forget\":false,\"note\":`, 1)
			}
			if err := h.cfg.Remember(old); err != nil {
				t.Fatal(err)
			}
			s := h.session(t)
			if _, err := h.engine.Send(s.ID, "Update the language preference", nil); err != nil {
				t.Fatal(err)
			}
			id := waitForCard(t, h, s.ID)
			if card := h.broker.Pending(s.ID)[0]; card.Command != "Replace:\n"+old+"\nWith:\n"+note {
				t.Fatalf("permission command = %q", card.Command)
			}
			if got, err := h.cfg.Memory(); err != nil || !slices.Equal(got, []string{old}) {
				t.Fatalf("notes before decision = %q, %v", got, err)
			}
			if err := h.broker.Resolve(id, perms.Decision{Kind: decision}); err != nil {
				t.Fatal(err)
			}
			waitIdle(t, s)
			if n := len(h.rec.ofType("permission")); n != 1 {
				t.Fatalf("permission cards = %d, want one", n)
			}
			want := old
			if decision == perms.DecideOnce {
				want = note
				if out := toolOutput(t, s, "remember"); !strings.Contains(out, "apply the new note") {
					t.Fatalf("result = %q", out)
				}
			}
			if got, err := h.cfg.Memory(); err != nil || !slices.Equal(got, []string{want}) {
				t.Fatalf("notes after decision = %q, %v", got, err)
			}
			doc, _, _, _ := s.Snapshot()
			if !slices.Equal(doc.Memory, []string{old}) {
				t.Fatalf("current conversation memory = %q", doc.Memory)
			}
		})
	}
}

func TestRememberWithEmptyReplace(t *testing.T) {
	const note = "Answer in Spanish"
	for _, tc := range []struct {
		name, fields, command string
		want                  []string
	}{
		{"Save", `\"replace\":\"\",`, note, []string{note}},
		{"Forget", `\"replace\":\"\",\"forget\":true,`, "Forget: " + note, nil},
	} {
		t.Run(tc.name, func(t *testing.T) {
			h := newHarness(t, "stream_remember.txt", "stream_plain.txt")
			h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeAsk })
			if tc.name == "Forget" {
				if err := h.cfg.Remember(note); err != nil {
					t.Fatal(err)
				}
			}
			for i, frame := range h.replay.scripts[0] {
				h.replay.scripts[0][i] = strings.Replace(frame, `{\"note\":`, "{"+tc.fields+`\"note\":`, 1)
			}
			s := h.session(t)
			if _, err := h.engine.Send(s.ID, tc.name+" the language preference", nil); err != nil {
				t.Fatal(err)
			}
			id := waitForCard(t, h, s.ID)
			if card := h.broker.Pending(s.ID)[0]; card.Command != tc.command {
				t.Fatalf("permission command = %q, want %q", card.Command, tc.command)
			}
			if err := h.broker.Resolve(id, perms.Decision{Kind: perms.DecideOnce}); err != nil {
				t.Fatal(err)
			}
			waitIdle(t, s)
			if got, err := h.cfg.Memory(); err != nil || !slices.Equal(got, tc.want) {
				t.Fatalf("notes = %q, %v, want %q", got, err, tc.want)
			}
		})
	}
}

func TestRememberPermission(t *testing.T) {
	for _, tc := range []struct{ args, command string }{
		{`{"note":"New","replace":"Old"}`, "Replace:\nOld\nWith:\nNew"},
		{`{"note":"New","replace":null}`, "New"},
		{`{"note":"New","replace":" \t"}`, "New"},
		{`{"note":"Old","replace":"  ","forget":true}`, "Forget: Old"},
		{`{"note":"Old","replace":null,"forget":true}`, "Forget: Old"},
		{`{"note":"New","replace":"Old","forget":true}`, ""},
		{`{"note":"New","replace":42}`, ""},
	} {
		call := llm.ToolCall{Function: llm.FunctionCall{Name: "remember", Arguments: tc.args}}
		record, err := permissionRecord(call)
		if tc.command == "" {
			if err == nil || record != nil {
				t.Errorf("permission for %s = %+v, %v", tc.args, record, err)
			}
		} else if err != nil || record == nil || record.Command != tc.command {
			t.Errorf("permission for %s = %+v, %v, want %q", tc.args, record, err, tc.command)
		}
	}
}
