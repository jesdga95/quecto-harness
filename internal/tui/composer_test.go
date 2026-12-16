package tui

import (
	"bytes"
	"strings"
	"testing"
)

func TestComposerUpDownNavigatesLinesWithoutScrollingChat(t *testing.T) {
	var chat []string
	for i := 0; i < 40; i++ {
		chat = append(chat, "chat line")
	}
	var draft []string
	for i := 0; i < 20; i++ {
		draft = append(draft, "draft row "+string(rune('A'+i)))
	}
	var out bytes.Buffer
	a := &app{
		out:         &out,
		width:       80,
		height:      30,
		theme:       themes[0],
		editing:     true,
		follow:      true,
		inputFollow: true,
		anchorIdx:   -1,
		histIdx:     -1,
		input:       strings.Join(draft, "\n"),
	}
	a.cursor = len([]rune(a.input))
	a.m.Items = []Item{{Kind: itemAssistant, Text: strings.Join(chat, "\n")}}
	a.draw()

	chatScrollBefore := a.m.Scroll
	followBefore := a.follow
	inputScrollAtBottom := a.inputScroll
	if a.m.InputTotal != 20 || a.m.InputVis >= 20 {
		t.Fatalf("expected overflowing composer, total=%d vis=%d", a.m.InputTotal, a.m.InputVis)
	}

	// Pressing Up 15 times must walk the cursor up inside the composer and scroll
	// the composer viewport up, WITHOUT touching chat scroll or follow.
	for i := 0; i < 15; i++ {
		a.handle(key{Name: "up"})
		a.draw()
	}
	if a.m.Scroll != chatScrollBefore || a.follow != followBefore {
		t.Fatalf("Up inside composer hijacked chat scroll: scroll=%d (want %d) follow=%v", a.m.Scroll, chatScrollBefore, a.follow)
	}
	if a.inputScroll >= inputScrollAtBottom {
		t.Fatalf("composer viewport did not scroll up with cursor: before=%d now=%d", inputScrollAtBottom, a.inputScroll)
	}
	vlines := layoutComposer(a.input, a.composerInner())
	row, _ := cursorInLayout(vlines, a.cursor)
	if row != 4 {
		t.Fatalf("expected cursor on visual row 4, got %d", row)
	}
}

func TestMouseWheelHitTestsComposerVsTranscript(t *testing.T) {
	var chat []string
	for i := 0; i < 40; i++ {
		chat = append(chat, "chat line")
	}
	var draft []string
	for i := 0; i < 20; i++ {
		draft = append(draft, "draft line")
	}
	var out bytes.Buffer
	a := &app{
		out:         &out,
		width:       80,
		height:      30,
		theme:       themes[0],
		editing:     true,
		follow:      true,
		inputFollow: true,
		anchorIdx:   -1,
		histIdx:     -1,
		input:       strings.Join(draft, "\n"),
	}
	a.cursor = len([]rune(a.input))
	a.m.Items = []Item{{Kind: itemAssistant, Text: strings.Join(chat, "\n")}}
	a.draw()

	chatBottom := a.m.Scroll
	inputBottom := a.inputScroll

	// Wheel UP over the composer scrolls ONLY the composer.
	a.handle(key{Name: "mouse", Btn: 64, X: 20, Y: a.m.BoxTop + 2, Down: true})
	a.draw()
	if a.inputScroll != inputBottom-2 {
		t.Fatalf("wheel over composer did not scroll composer: got %d want %d", a.inputScroll, inputBottom-2)
	}
	if !a.follow || a.m.Scroll != chatBottom {
		t.Fatalf("wheel over composer touched transcript: follow=%v scroll=%d", a.follow, a.m.Scroll)
	}

	// Wheel UP over the transcript (row 4) scrolls ONLY the transcript.
	inputNow := a.inputScroll
	a.handle(key{Name: "mouse", Btn: 64, X: 20, Y: 4, Down: true})
	a.draw()
	if a.m.Scroll != chatBottom-2 {
		t.Fatalf("wheel over transcript did not scroll transcript: got %d want %d", a.m.Scroll, chatBottom-2)
	}
	if a.inputScroll != inputNow {
		t.Fatalf("wheel over transcript touched composer scroll: got %d want %d", a.inputScroll, inputNow)
	}
}

func TestComposerTrailingSpacesAdvanceCursor(t *testing.T) {
	vlines := layoutComposer("hi    ", 40)
	row, col := cursorInLayout(vlines, 6)
	if row != 0 || col != 6 {
		t.Fatalf("trailing spaces did not advance cursor: row=%d col=%d (want 0,6)", row, col)
	}
}

func TestComposerMouseDragSelectionIgnoresBorderAndReplacesText(t *testing.T) {
	var out bytes.Buffer
	a := &app{
		out:         &out,
		width:       80,
		height:      24,
		theme:       themes[0],
		editing:     true,
		follow:      true,
		inputFollow: true,
		anchorIdx:   -1,
		histIdx:     -1,
		selAnchor:   -1,
		input:       "hello world today",
		cursor:      17,
	}
	a.m.Items = []Item{{Kind: itemAssistant, Text: "hi"}}
	a.draw()

	textStartX := a.composerLeft() + 3 // 1-based col of 'h'
	textRowY := a.m.BoxTop + 1

	// Clicking directly on the ┃ border bar must not start a selection.
	a.handle(key{Name: "mouse", Btn: 0, X: textStartX - 2, Y: textRowY, Down: true})
	if a.selecting || a.selAnchor >= 0 {
		t.Fatalf("border click started selection: selecting=%v anchor=%d", a.selecting, a.selAnchor)
	}

	// Press at "world" (offset 6), drag to offset 11, release.
	a.handle(key{Name: "mouse", Btn: 0, X: textStartX + 6, Y: textRowY, Down: true})
	a.handle(key{Name: "mouse", Btn: 32, X: textStartX + 11, Y: textRowY, Down: true})
	a.handle(key{Name: "mouse", Btn: 0, X: textStartX + 11, Y: textRowY, Down: false})

	lo, hi, ok := a.selRangeLocked()
	if !ok || lo != 6 || hi != 11 {
		t.Fatalf("expected selection [6,11), got [%d,%d) ok=%v", lo, hi, ok)
	}

	// Render with active selection: highlight appears and terminal cursor hides.
	out.Reset()
	a.draw()
	frame := out.String()
	if !strings.Contains(frame, "\x1b[7m") {
		t.Fatal("selected range not highlighted in rendered frame")
	}
	if strings.Contains(frame, "\x1b[?25h") {
		t.Fatal("terminal cursor stayed visible while selection was active")
	}

	// Typing replaces the selected word "world" with "quecto".
	a.insertText("quecto")
	if a.input != "hello quecto today" {
		t.Fatalf("typing over selection gave %q, want %q", a.input, "hello quecto today")
	}
}

func TestComposerShiftArrowSelectionAndBackspaceDelete(t *testing.T) {
	a := &app{
		editing:   true,
		selAnchor: -1,
		input:     "abcdef",
		cursor:    1,
	}
	a.handle(key{Name: "shift-right"})
	a.handle(key{Name: "shift-right"})
	a.handle(key{Name: "shift-right"})
	lo, hi, ok := a.selRangeLocked()
	if !ok || lo != 1 || hi != 4 {
		t.Fatalf("shift-right selection = [%d,%d) ok=%v", lo, hi, ok)
	}
	a.handle(key{Name: "backspace"})
	if a.input != "aef" || a.cursor != 1 {
		t.Fatalf("backspace on selection gave input=%q cursor=%d", a.input, a.cursor)
	}
}
