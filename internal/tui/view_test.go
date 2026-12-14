package tui

import (
	"bytes"
	"strings"
	"testing"
)

func TestDockShowsThePermission(t *testing.T) {
	m := Model{Perm: &Pending{Tool: "bash", Command: "git status", Description: "Show the working tree", Prefix: "git status"}}
	out := strings.Join(dockLines(m, 60), "\n")
	for _, want := range []string{"git status", "Show the working tree", "once", "always", "deny", "Enter answers"} {
		if !strings.Contains(out, want) {
			t.Fatalf("dock lacks %q:\n%s", want, out)
		}
	}
}

func TestDockOffersAllowAlwaysForBashOnly(t *testing.T) {
	write := Model{Perm: &Pending{Tool: "write", Command: "/p/a.go"}}
	if out := strings.Join(dockLines(write, 60), "\n"); strings.Contains(out, "always") {
		t.Fatalf("write offered always:\n%s", out)
	}
}

func TestFieldLeavesTheCursorToTheTerminal(t *testing.T) {
	box, row, col := inputBox(Model{}, 40, false, "abc", 0)
	if strings.Contains(strings.Join(box, "\n"), "▌") {
		t.Fatal("the field draws its own cursor")
	}
	if row != 1 || col != 3 {
		t.Fatalf("cursor lands at %d,%d", row, col)
	}
	var m Model
	m.reset(Snapshot{ID: "s1"})
	var buf bytes.Buffer
	draw(&buf, &m, 40, 10, false, "", nil, 0)
	if !strings.Contains(buf.String(), "\x1b[?25h") {
		t.Fatal("draw hides the terminal cursor")
	}
}

func TestPaletteListsAndMarksTheCursor(t *testing.T) {
	p := palette{Cursor: 0, Items: []command{{"Suggested", "New session", nil}, {"System", "Quit", nil}}}
	out := strings.Join(paletteFrame(p, 80, 20), "\n")
	for _, want := range []string{"Search commands", "Suggested", "Quit", "▌", "New session"} {
		if !strings.Contains(out, want) {
			t.Fatalf("palette lacks %q:\n%s", want, out)
		}
	}
}

func TestFieldCapsAtSixteenRows(t *testing.T) {
	box, _, _ := inputBox(Model{}, 40, true, strings.Repeat("a", 2000), 0)
	n := 0
	for _, l := range box[1:] {
		body := strings.TrimSpace(strings.TrimPrefix(strip(l), "┃"))
		if body != "" && strings.Trim(body, "a… ▌") == "" {
			n++
		}
	}
	if n != 16 {
		t.Fatalf("field drew %d rows, want 16", n)
	}
	first := strings.TrimSpace(strings.TrimPrefix(strip(box[1]), "┃"))
	if !strings.HasPrefix(first, "…") {
		t.Fatalf("cut field does not mark itself: %q", first)
	}
}

func TestDrawFillsExactRows(t *testing.T) {
	var m Model
	m.reset(Snapshot{ID: "s1"})
	var buf bytes.Buffer
	draw(&buf, &m, 40, 10, false, "", nil, 0)
	if got := strings.Count(buf.String(), "\x1b["); got == 0 {
		t.Fatal("no escape written")
	}
	if got := strings.Count(buf.String(), ";1H"); got != 10 {
		t.Fatalf("placed %d rows, want 10", got)
	}
}
