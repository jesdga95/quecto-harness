package agent

import (
	"slices"
	"testing"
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
