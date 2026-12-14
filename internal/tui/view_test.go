package tui

import (
	"bytes"
	"strings"
	"testing"
)

func TestDockShowsThePermission(t *testing.T) {
	m := Model{Perm: &Pending{Tool: "bash", Command: "git status", Description: "Show the working tree", Prefix: "git status"}}
	out := strings.Join(dockLines(m, 60), "\n")
	for _, want := range []string{"git status", "Show the working tree", "a always", "d deny"} {
		if !strings.Contains(out, want) {
			t.Fatalf("dock lacks %q:\n%s", want, out)
		}
	}
}

func TestDockOffersAllowAlwaysForBashOnly(t *testing.T) {
	write := Model{Perm: &Pending{Tool: "write", Command: "/p/a.go"}}
	if out := strings.Join(dockLines(write, 60), "\n"); strings.Contains(out, "a always") {
		t.Fatalf("write offered always:\n%s", out)
	}
}

func TestDrawFillsExactRows(t *testing.T) {
	var m Model
	m.reset(Snapshot{ID: "s1"})
	var buf bytes.Buffer
	draw(&buf, &m, 40, 10, false, "")
	if got := strings.Count(buf.String(), "\x1b["); got == 0 {
		t.Fatal("no escape written")
	}
	if got := strings.Count(buf.String(), ";1H"); got != 10 {
		t.Fatalf("placed %d rows, want 10", got)
	}
}
