package tui

import (
	"bytes"
	"regexp"
	"strconv"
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
	box, row, col := inputBox(Model{}, 40, false, "abc", 0, themes[0], false, 0)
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
	box, _, _ := inputBox(Model{}, 40, true, strings.Repeat("a", 2000), 0, themes[0], false, 0)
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
	line := span([]string{"code"}, themes[0].BgCode, 20, 0, 2, themes[0].Page)[0]
	if !strings.Contains(line, themes[0].BgCode) {
		t.Fatal("the line has no background")
	}
	if utf8.RuneCountInString(strip(line)) != 20 {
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

func TestCardBoxPaintsBothMargins(t *testing.T) {
	m := Model{Perm: &Pending{Tool: "bash", Command: "ls"}}
	box, _, _ := inputBox(m, 40, true, "hi", 0, themes[0], true, boxLeft)
	bg := themes[0].BgCard
	for _, l := range box[:len(box)-2] {
		if !strings.HasPrefix(l, themes[0].Page+strings.Repeat(" ", 2)+bg) {
			t.Fatalf("no card background on the margin: %q", l)
		}
		if !strings.HasSuffix(l, themes[0].Page+"  ") {
			t.Fatalf("no page gap on the right: %q", l)
		}
		if utf8.RuneCountInString(strip(l)) != 40 {
			t.Fatalf("row is %d wide", utf8.RuneCountInString(strip(l)))
		}
	}
}

func TestToolBlockCoversTheWholeRow(t *testing.T) {
	m := Model{Items: []Item{{Kind: itemTool, Name: "bash", Args: `{"command":"ls"}`, Output: "a.go"}}}
	bg := themes[0].BgCode
	found := false
	for _, l := range firstOf(transcript(m, 40, themes[0])) {
		if !strings.Contains(l, bg) {
			continue
		}
		found = true
		if utf8.RuneCountInString(strip(l)) != 40 {
			t.Fatalf("row is %d wide", utf8.RuneCountInString(strip(l)))
		}
		if !strings.Contains(l, reset+themes[0].Page+"  ") {
			t.Fatalf("row touches the right edge: %q", l)
		}
	}
	if !found {
		t.Fatal("no block carried a background")
	}
}

func TestEmptyFrameKeepsTheHintsAtTheBottom(t *testing.T) {
	var b bytes.Buffer
	var m Model
	draw(&b, &m, 60, 20, false, "", nil, 0, themes[0])
	rows := regexp.MustCompile(`\x1b\[\d+;1H`).Split(b.String(), -1)[1:]
	if len(rows) < 20 {
		t.Fatalf("frame has %d rows", len(rows))
	}
	if !strings.Contains(rows[len(rows)-2], "ctrl+s sessions") {
		t.Fatalf("hints are not one row above the edge: %q", rows[len(rows)-2])
	}
	if !strings.Contains(rows[6], "QUECTO") {
		t.Fatalf("the box is not centred: %q", rows[9])
	}
}

func TestShortRowsTakeThePageColour(t *testing.T) {
	var b bytes.Buffer
	var m Model
	draw(&b, &m, 40, 12, false, "", nil, 0, themes[0])
	if !strings.Contains(b.String(), themes[0].Page) {
		t.Fatal("frame rows carry no page colour")
	}
}

func TestCursorSitsAfterTheTypedText(t *testing.T) {
	var b bytes.Buffer
	var m Model
	draw(&b, &m, 40, 12, false, "abc", nil, 0, themes[0])
	at := regexp.MustCompile(`\x1b\[(\d+);(\d+)H\x1b\[\?25h`).FindStringSubmatch(b.String())
	if at == nil {
		t.Fatal("no cursor placed")
	}
	body := regexp.MustCompile(`\x1b\[` + at[1] + `;1H(.*?)(\x1b\[\d+;1H|$)`).FindStringSubmatch(b.String())
	if body == nil {
		t.Fatal("no row under the cursor")
	}
	row := strip(body[1])
	at2 := strings.Index(row, "abc")
	if at2 < 0 {
		t.Fatalf("no typed text on the cursor row: %q", row)
	}
	want := strconv.Itoa(utf8.RuneCountInString(row[:at2]) + 3 + 1)
	if at[2] != want {
		t.Fatalf("cursor at %s, text ends at %s", at[2], want)
	}
}

func itoa(n int) string {
	if n == 0 {
		return "0"
	}
	var b []byte
	for n > 0 {
		b = append([]byte{byte('0' + n%10)}, b...)
		n /= 10
	}
	return string(b)
}

func TestBlockIsASquareCard(t *testing.T) {
	m := Model{Items: []Item{{Kind: itemTool, Name: "bash", Args: `{"command":"ls"}`, Output: "a.go"}}}
	bg := themes[0].BgCode
	page := themes[0].Page
	rows := 0
	for _, l := range firstOf(transcript(m, 40, themes[0])) {
		if !strings.Contains(l, bg) {
			continue
		}
		rows++
		if !strings.HasPrefix(l, page+"  "+bg) {
			t.Fatalf("left margin is not page: %q", l)
		}
		if !strings.HasPrefix(strip(l), "  ") {
			t.Fatalf("card starts too far left: %q", strip(l))
		}
		if !strings.HasSuffix(l, page+"  "+reset) {
			t.Fatalf("right margin is not page: %q", l)
		}
		if utf8.RuneCountInString(strip(l)) != 40 {
			t.Fatalf("row is %d wide", utf8.RuneCountInString(strip(l)))
		}
	}
	if rows < 3 {
		t.Fatalf("only %d rows of card", rows)
	}
}

func firstOf(lines []string, _ []int) []string { return lines }

func TestWrapBreaksOnSpaces(t *testing.T) {
	for _, l := range wrap("the quick brown fox jumps over the lazy dog again and again", 20) {
		if utf8.RuneCountInString(l) > 20 {
			t.Fatalf("line is %d wide: %q", utf8.RuneCountInString(l), l)
		}
		if strings.HasPrefix(l, " ") || strings.HasSuffix(l, " ") {
			t.Fatalf("line keeps a stray space: %q", l)
		}
	}
	wide := wrap("abcdefghijklmnopqrstuvwxyz", 10)
	if len(wide) != 3 || wide[0] != "abcdefghij" {
		t.Fatalf("a long word does not hard break: %q", wide)
	}
}

func TestWrapKeepsBlankLines(t *testing.T) {
	if got := wrap("a\n\nb", 10); len(got) != 3 || got[1] != "" {
		t.Fatalf("blank line lost: %q", got)
	}
}

func TestUserCardKeepsEveryLine(t *testing.T) {
	m := Model{Items: []Item{{Kind: itemUser, Text: "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu"}}}
	lines, owner := transcript(m, 40, themes[0])
	text := strip(strings.Join(lines, ""))
	for _, w := range []string{"alpha", "lambda", "mu"} {
		if !strings.Contains(text, w) {
			t.Fatalf("%q is missing from the card", w)
		}
	}
	for _, l := range lines {
		if utf8.RuneCountInString(strip(l)) > 40 {
			t.Fatalf("row overflows: %q", strip(l))
		}
	}
	if owner[1] != 0 {
		t.Fatalf("card rows are not tied to the item: %v", owner)
	}
}

func TestScrollHoldsWhileTextGrows(t *testing.T) {
	var b bytes.Buffer
	m := Model{Items: []Item{{Kind: itemAssistant, Text: "alpha"}, {Kind: itemAssistant, Text: "beta"}}}
	first := func() string {
		b.Reset()
		draw(&b, &m, 40, 12, false, "", nil, 0, themes[0])
		rows := regexp.MustCompile(`\x1b\[\d+;1H`).Split(b.String(), -1)[1:]
		return strip(rows[0])
	}
	before := first()
	m.Items[0].Text = "alpha\nmore\nmore\nmore"
	after := first()
	if !strings.Contains(before, "alpha") || !strings.Contains(after, "alpha") {
		t.Fatalf("top row moved: %q then %q", before, after)
	}
}
