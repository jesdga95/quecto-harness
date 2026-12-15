package tui

import (
	"bytes"
	"strings"
	"testing"
)

func TestThemePickLivePreviewsAndSavesWithoutNotice(t *testing.T) {
	a := &app{theme: themes[0]}
	a.openThemes()
	if a.pickIdx != 0 {
		t.Fatalf("the window opens on %d", a.pickIdx)
	}
	// Moving down live-previews theme[1].
	a.pickKey(key{Name: "down"})
	if a.theme.Name != themes[1].Name {
		t.Fatalf("live preview did not switch theme, got %q", a.theme.Name)
	}
	// Pressing Esc reverts back to themes[0].
	a.pickKey(key{Name: "esc"})
	if a.theme.Name != themes[0].Name {
		t.Fatalf("esc did not revert theme, got %q", a.theme.Name)
	}
	// Re-open, select theme[1] and Enter saves it cleanly.
	a.openThemes()
	a.pickKey(key{Name: "down"})
	a.pickKey(key{Name: "enter"})
	if a.theme.Name != themes[1].Name {
		t.Fatalf("theme is %q", a.theme.Name)
	}
	if a.m.Notice != "" {
		t.Fatalf("the pick wrote %q to the chat", a.m.Notice)
	}
	if a.pick {
		t.Fatal("the window stayed open")
	}
}

func TestSessionPickStillOpensSessions(t *testing.T) {
	a := &app{}
	a.openSessions()
	if a.pickKind != "" || a.pickIdx != 0 || !a.pick {
		t.Fatalf("switcher state %q %d %v", a.pickKind, a.pickIdx, a.pick)
	}
	if items := a.pickItems(); len(items) != 1 || !strings.Contains(items[0].Name, "New session") {
		t.Fatalf("items %+v", items)
	}
}

func TestClickExpandsAToolCard(t *testing.T) {
	a := &app{}
	a.m.Items = []Item{{Kind: itemTool, Name: "bash", Output: "1\n2\n3\n4\n5\n6\n7\n8\n9\n10"}}
	a.m.RowItem = []int{0, 0, 0}
	if id := a.expand(2); id == "" {
		t.Fatal("the click did not hit the card")
	}
	if !a.m.Items[0].Expanded {
		t.Fatal("the card did not expand")
	}
	a.expand(2)
	if a.m.Items[0].Expanded {
		t.Fatal("the card did not fold back")
	}
}

func TestClickIgnoresShortCards(t *testing.T) {
	a := &app{}
	a.m.Items = []Item{{Kind: itemTool, Name: "bash", Output: "1"}}
	a.m.RowItem = []int{0}
	if a.expand(1) != "" || a.m.Items[0].Expanded {
		t.Fatal("a short card expanded")
	}
}

func TestScrollAnchorsOnItemOffsetAndScrollsDownInsideTallItem(t *testing.T) {
	// Reproduce the exact scroll-up-then-can't-scroll-down bug:
	// One tall item spans 25 rows; scrolling up to row 5 and then scrolling
	// down by 3 must advance to row 8 instead of snapping back to row 0.
	var textLines []string
	for i := 0; i < 30; i++ {
		textLines = append(textLines, "paragraph line")
	}
	var out bytes.Buffer
	a := &app{
		out:       &out,
		width:     60,
		height:    16,
		theme:     themes[0],
		follow:    true,
		anchorIdx: -1,
	}
	a.m.Items = []Item{{Kind: itemAssistant, Seq: 7, Text: strings.Join(textLines, "\n")}}

	a.draw()
	bottom := a.m.Scroll
	if bottom <= 10 {
		t.Fatalf("expected scrollable transcript, bottom=%d", bottom)
	}

	// Scroll up by 10 rows.
	a.scroll(-10)
	a.draw()
	upPos := a.m.Scroll
	if upPos != bottom-10 {
		t.Fatalf("scroll up landed at %d, want %d (anchorOff=%d)", upPos, bottom-10, a.anchorOff)
	}

	// Now scroll back down by 3 rows inside the same tall item.
	a.scroll(3)
	a.draw()
	if a.m.Scroll != upPos+3 {
		t.Fatalf("scroll down snapped back! landed at %d, want %d (anchorOff=%d)", a.m.Scroll, upPos+3, a.anchorOff)
	}

	// Scrolling all the way down re-engages follow automatically.
	a.scroll(50)
	if !a.follow {
		t.Fatal("scrolling to bottom did not re-enable follow")
	}
}

func TestScrollDownNeverSnapsBackAcrossSharedSeqOrWaitingState(t *testing.T) {
	// Reproduce the exact bug: one assistant entry produces reasoning +
	// assistant prose + tool call ALL sharing Seq=2, PLUS a waiting permission
	// card is active. Scrolling UP and then DOWN (with arrow down and mouse
	// wheel) must move monotonically down to the bottom with zero snap-back.
	var prose []string
	for i := 0; i < 30; i++ {
		prose = append(prose, "assistant paragraph line")
	}
	var out bytes.Buffer
	a := &app{
		out:       &out,
		width:     70,
		height:    22,
		theme:     themes[0],
		editing:   true,
		follow:    true,
		anchorIdx: -1,
	}
	a.m.reset(Snapshot{
		ID:    "s1",
		State: "deciding",
		Entries: []Entry{
			{Seq: 1, Kind: "user", Content: "check it"},
			{
				Seq:       2,
				Kind:      "assistant",
				Reasoning: "step one\nstep two\nstep three",
				Content:   strings.Join(prose, "\n"),
				ToolCalls: []ToolCall{{ID: "c1", Function: Function{Name: "bash", Arguments: `{"command":"ls -la"}`}}},
			},
		},
		Pending: []Pending{{ID: "p1", Tool: "bash", Command: "ls -la", Prefix: "ls"}},
	})

	a.draw()
	bottom := a.m.Scroll
	if bottom < 15 {
		t.Fatalf("expected tall transcript, bottom=%d", bottom)
	}

	// Scroll up 15 rows.
	a.scroll(-15)
	a.draw()
	prev := a.m.Scroll
	if prev != bottom-15 {
		t.Fatalf("scroll up landed at %d, want %d", prev, bottom-15)
	}

	// Scroll down repeatedly via mouse wheel AND down arrow while in waiting state.
	for step := 0; step < 4; step++ {
		a.handle(key{Name: "mouse", Btn: 65, Down: true})
		a.draw()
		if a.m.Scroll <= prev && !a.follow {
			t.Fatalf("step %d: wheel down snapped back! prev=%d now=%d", step, prev, a.m.Scroll)
		}
		prev = a.m.Scroll
	}
	// Down arrow while waiting on horizontal permission card must also scroll down.
	if !a.follow {
		a.handle(key{Name: "down"})
		a.draw()
		if a.m.Scroll <= prev && !a.follow {
			t.Fatalf("down arrow while waiting did not scroll down: prev=%d now=%d", prev, a.m.Scroll)
		}
	}
	// Left/Right still switches the horizontal permission selection cleanly.
	a.handle(key{Name: "right"})
	if a.m.PermIdx != 1 {
		t.Fatalf("right arrow did not move permission selection: %d", a.m.PermIdx)
	}
}

func TestScrollFullSweepUpAndDownIsStrictlyMonotonic(t *testing.T) {
	// Include repeated tool permissions with empty IDs, reasoning, prose and
	// tool outputs, then sweep from bottom -> top -> bottom verifying zero loops
	// or snap-backs at any row.
	var entries []Entry
	seq := 1
	for turn := 0; turn < 6; turn++ {
		entries = append(entries, Entry{Seq: seq, Kind: "user", Content: "question"})
		seq++
		entries = append(entries, Entry{
			Seq:       seq,
			Kind:      "assistant",
			Reasoning: "line1\nline2\nline3\nline4",
			Content:   "alpha\nbeta\ngamma\ndelta\nepsilon\nzeta",
			ToolCalls: []ToolCall{{ID: "", Function: Function{Name: "read", Arguments: `{"path":"a.go"}`}}},
		})
		seq++
		entries = append(entries, Entry{
			Seq:        seq,
			Kind:       "tool",
			ToolName:   "read",
			Content:    "pkg\nline2\nline3\nline4",
			Permission: &PermissionEntry{ID: "", Tool: "read", Command: "a.go", Decision: "once"},
		})
		seq++
	}
	var out bytes.Buffer
	a := &app{out: &out, width: 70, height: 20, theme: themes[0], editing: true, follow: true, anchorIdx: -1}
	a.m.reset(Snapshot{ID: "s1", Entries: entries})
	a.draw()
	bottom := a.m.Scroll
	if bottom < 30 {
		t.Fatalf("expected long transcript, bottom=%d", bottom)
	}

	// Sweep all the way UP to 0.
	prev := bottom
	for steps := 0; steps < 200 && a.m.Scroll > 0; steps++ {
		a.scroll(-3)
		a.draw()
		if a.m.Scroll >= prev {
			t.Fatalf("scroll up stuck or reversed at step %d: prev=%d now=%d", steps, prev, a.m.Scroll)
		}
		prev = a.m.Scroll
	}
	if a.m.Scroll != 0 {
		t.Fatalf("did not reach top: scroll=%d", a.m.Scroll)
	}

	// Sweep all the way DOWN back to bottom.
	prev = 0
	for steps := 0; steps < 200 && !a.follow; steps++ {
		a.scroll(3)
		a.draw()
		if a.m.Scroll <= prev {
			t.Fatalf("scroll down looped/snapped back at step %d: prev=%d now=%d", steps, prev, a.m.Scroll)
		}
		prev = a.m.Scroll
	}
	if !a.follow || a.m.Scroll != bottom {
		t.Fatalf("did not reach bottom cleanly: follow=%v scroll=%d bottom=%d", a.follow, a.m.Scroll, bottom)
	}
}

func TestScrollAnchorsOnTheTopItem(t *testing.T) {
	a := &app{}
	a.m.Items = []Item{{Kind: itemAssistant, ID: "a4", Text: "a", Seq: 4}, {Kind: itemAssistant, ID: "a9", Text: "b", Seq: 9}}
	a.m.Owner = []int{0, 0, -1, 1, 1}
	a.m.TotalRows = 5
	a.m.ViewRows = 2
	a.m.Scroll = 3
	a.scroll(0)
	if a.anchorIdx != 1 || a.anchorOff != 0 {
		t.Fatalf("anchor idx=%d off=%d", a.anchorIdx, a.anchorOff)
	}
	if a.follow {
		t.Fatal("scrolling kept follow on")
	}
}

func TestSlashPopupFilterNavigateAndTabComplete(t *testing.T) {
	a := &app{editing: true}
	a.edit(key{Rune: '/'})
	menu := a.slashMenu()
	if menu == nil || len(menu.Items) < 10 {
		t.Fatalf("expected slash menu on '/', got %+v", menu)
	}
	a.edit(key{Rune: 'e'})
	a.edit(key{Rune: 'f'})
	menu = a.slashMenu()
	if menu == nil || len(menu.Items) == 0 || menu.Items[0].Name != "/effort" {
		t.Fatalf("expected /effort first for '/ef', got %+v", menu)
	}
	a.edit(key{Name: "tab"})
	if a.input != "/effort " {
		t.Fatalf("tab completion produced %q, want %q", a.input, "/effort ")
	}
	if a.slashMenu() != nil {
		t.Fatal("slash menu stayed open after tab completion with space")
	}
}

func TestComposerCursorEditing(t *testing.T) {
	a := &app{editing: true}
	a.edit(key{Rune: 'a'})
	a.edit(key{Rune: 'c'})
	a.edit(key{Name: "left"})
	a.edit(key{Rune: 'b'})
	if a.input != "abc" || a.cursor != 2 {
		t.Fatalf("got input=%q cursor=%d", a.input, a.cursor)
	}
	a.edit(key{Name: "delete"})
	if a.input != "ab" || a.cursor != 2 {
		t.Fatalf("after delete: input=%q cursor=%d", a.input, a.cursor)
	}
	a.edit(key{Name: "newline"})
	a.edit(key{Rune: 'x'})
	if a.input != "ab\nx" || a.cursor != 4 {
		t.Fatalf("after newline: input=%q cursor=%d", a.input, a.cursor)
	}
}

func TestPickProject(t *testing.T) {
	if got, _ := pickProject("", []string{"/a", "/b"}); got != "/a" {
		t.Fatalf("default is %q", got)
	}
	if got, err := pickProject("/b", []string{"/a", "/b"}); err != nil || got != "/b" {
		t.Fatalf("asked gave %q, %v", got, err)
	}
	if _, err := pickProject("/c", []string{"/a"}); err == nil {
		t.Fatal("an unlisted folder passed")
	}
}

func TestDoubleCtrlCQuitsWithoutClearingInputOrOptions(t *testing.T) {
	a := &app{
		editing: true,
		input:   "important draft",
		cursor:  15,
		pick:    true,
	}
	quit, _ := a.handle(key{Name: "ctrl-c"})
	if quit {
		t.Fatal("first Ctrl+C quit immediately")
	}
	if a.input != "important draft" {
		t.Fatalf("first Ctrl+C wiped input: %q", a.input)
	}
	if !a.pick {
		t.Fatal("first Ctrl+C closed open options")
	}
	if !a.quitArm || !strings.Contains(a.m.Notice, "Ctrl+C again") {
		t.Fatalf("first Ctrl+C did not arm confirmation: arm=%v notice=%q", a.quitArm, a.m.Notice)
	}

	// Any other key disarms quit confirmation without quitting.
	a.handle(key{Name: "down"})
	if a.quitArm {
		t.Fatal("other key did not disarm quit confirmation")
	}

	// Two consecutive Ctrl+C presses quit cleanly.
	quit, _ = a.handle(key{Name: "ctrl-c"})
	if quit {
		t.Fatal("re-armed first Ctrl+C quit early")
	}
	quit, _ = a.handle(key{Name: "ctrl-c"})
	if !quit {
		t.Fatal("second Ctrl+C did not quit")
	}
}

func TestDoubleEscArmsAndDisarmsStopWhileBusy(t *testing.T) {
	a := &app{editing: true}
	a.m.Status = "running"

	a.handle(key{Name: "esc"})
	if !a.stopArm || !strings.Contains(a.m.Notice, "Esc again to stop") {
		t.Fatalf("first Esc while busy did not arm stop: arm=%v notice=%q", a.stopArm, a.m.Notice)
	}
	// Any other key continues normally and disarms stop.
	a.handle(key{Rune: 'a'})
	if a.stopArm {
		t.Fatal("typing a key did not disarm stop confirmation")
	}
	if a.input != "a" {
		t.Fatalf("key after armed Esc was dropped: input=%q", a.input)
	}

	// Re-arm and confirm second Esc disarms and triggers stop path.
	a.handle(key{Name: "esc"})
	if !a.stopArm {
		t.Fatal("Esc did not re-arm stop")
	}
	a.handle(key{Name: "esc"})
	if a.stopArm {
		t.Fatal("second Esc left stop armed")
	}
}

func TestDrainKeysCoalescesTrackpadBurstAndCachesLongTranscript(t *testing.T) {
	var out bytes.Buffer
	a := &app{
		out:         &out,
		width:       100,
		height:      30,
		theme:       themes[0],
		editing:     true,
		follow:      true,
		inputFollow: true,
		anchorIdx:   -1,
		histIdx:     -1,
		keys:        make(chan key, 512),
	}
	for i := 0; i < 400; i++ {
		a.m.Items = append(a.m.Items, Item{
			Kind: itemAssistant,
			Text: "Paragraph with **bold** and `inline code` to simulate a large conversation.",
		})
	}
	a.draw()
	bottom := a.m.Scroll
	if len(a.m.itemCache) != 400 {
		t.Fatalf("expected 400 cached items, got %d", len(a.m.itemCache))
	}

	// Queue 40 wheel-up events at once (trackpad burst) + 1 reverse wheel-down.
	for i := 0; i < 39; i++ {
		a.keys <- key{Name: "mouse", Btn: 64, X: 20, Y: 5, Down: true}
	}
	if quit, err := a.drainKeys(key{Name: "mouse", Btn: 64, X: 20, Y: 5, Down: true}); quit || err != nil {
		t.Fatalf("drainKeys failed: quit=%v err=%v", quit, err)
	}
	// All 40 ticks were drained in one batch and clamped to a smooth max per-frame step.
	if len(a.keys) != 0 {
		t.Fatalf("keys channel still has %d unconsumed events", len(a.keys))
	}
	a.draw()
	if a.m.Scroll != bottom-10 {
		t.Fatalf("expected burst clamped to -10 rows, got scroll=%d (bottom=%d)", a.m.Scroll, bottom)
	}
}
