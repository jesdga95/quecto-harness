package tui

import (
	"bytes"
	"strings"
	"testing"
	"unicode/utf8"
)

func dock(m Model) string {
	var out []string
	for _, b := range dockBlocks(m, 60, themes[0]) {
		out = append(out, b...)
	}
	return strings.Join(out, "\n")
}

func TestDockShowsThePermission(t *testing.T) {
	m := Model{Perm: &Pending{Tool: "bash", Command: "git status", Description: "Show the working tree", Prefix: "git status"}}
	out := dock(m)
	for _, want := range []string{"git status", "Show the working tree", "once", "always", "deny", "Enter answers"} {
		if !strings.Contains(out, want) {
			t.Fatalf("dock lacks %q:\n%s", want, out)
		}
	}
}

func TestDockOffersAllowAlwaysForBashOnly(t *testing.T) {
	write := Model{Perm: &Pending{Tool: "write", Command: "/p/a.go"}}
	if out := dock(write); strings.Contains(out, "always") {
		t.Fatalf("write offered always:\n%s", out)
	}
}

func TestFieldLeavesTheCursorToTheTerminal(t *testing.T) {
	box, row, col := inputBox(Model{}, 40, false, "abc", 0, themes[0], false)
	if strings.Contains(strings.Join(box, "\n"), "▌") {
		t.Fatal("the field draws its own cursor")
	}
	if row != 1 || col != 3 {
		t.Fatalf("cursor lands at %d,%d", row, col)
	}
	var m Model
	m.reset(Snapshot{ID: "s1"})
	var buf bytes.Buffer
	draw(&buf, &m, 40, 10, false, "", nil, 0, themes[0])
	if !strings.Contains(buf.String(), "\x1b[?25h") {
		t.Fatal("draw hides the terminal cursor")
	}
}

func TestPaletteListsAndMarksTheCursor(t *testing.T) {
	p := palette{Cursor: 0, Items: []command{{"Suggested", "New session", nil}, {"System", "Quit", nil}}}
	out := strings.Join(paletteFrame(p, 80, 20, themes[0]), "\n")
	for _, want := range []string{"Search commands", "Suggested", "Quit", "▌", "New session"} {
		if !strings.Contains(out, want) {
			t.Fatalf("palette lacks %q:\n%s", want, out)
		}
	}
}

func TestFieldCapsAtSixteenRows(t *testing.T) {
	box, _, _ := inputBox(Model{}, 40, true, strings.Repeat("a", 2000), 0, themes[0], false)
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

func TestSpanPaintsTheWholeWidth(t *testing.T) {
	line := span([]string{"code"}, themes[0].BgCode, 20)[0]
	if !strings.HasPrefix(line, themes[0].BgCode) {
		t.Fatal("the line has no background")
	}
	if utf8.RuneCountInString(strip(line)) != 18 {
		t.Fatalf("the block is %d wide", utf8.RuneCountInString(strip(line)))
	}
}

func TestThemeFallbackIsBasalt(t *testing.T) {
	if themeByName("nope").Name != "basalt" {
		t.Fatal("an unknown theme does not fall back to basalt")
	}
}

func TestDrawFillsExactRows(t *testing.T) {
	var m Model
	m.reset(Snapshot{ID: "s1"})
	var buf bytes.Buffer
	draw(&buf, &m, 40, 10, false, "", nil, 0, themes[0])
	if got := strings.Count(buf.String(), "\x1b["); got == 0 {
		t.Fatal("no escape written")
	}
	if got := strings.Count(buf.String(), ";1H"); got != 10 {
		t.Fatalf("placed %d rows, want 10", got)
	}
}
