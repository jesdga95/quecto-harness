package tui

import (
	"bytes"
	"strings"
	"testing"
)

func TestChatDragSelectionHighlightsAndExtractsCleanText(t *testing.T) {
	var out bytes.Buffer
	a := &app{
		out:              &out,
		width:            80,
		height:           24,
		theme:            themes[0],
		editing:          true,
		follow:           true,
		inputFollow:      true,
		anchorIdx:        -1,
		histIdx:          -1,
		selAnchor:        -1,
		chatSelAnchorRow: -1,
	}
	a.m.Items = []Item{
		{Kind: itemAssistant, Text: "First line alpha beta\nSecond line gamma delta"},
	}
	a.draw()

	// Find the screen row containing "First line alpha beta".
	targetRow := -1
	startCol := -1
	for i, pl := range a.m.TransPlain {
		if idx := strings.Index(pl, "alpha beta"); idx >= 0 {
			targetRow = i
			startCol = idx
			break
		}
	}
	if targetRow < 0 {
		t.Fatalf("could not locate target text in TransPlain: %q", a.m.TransPlain)
	}
	screenY := a.m.HeaderRows + (targetRow - a.m.Scroll) + 1
	// Drag from "alpha" to end of "beta" (10 chars).
	a.handle(key{Name: "mouse", Btn: 0, X: startCol + 1, Y: screenY, Down: true})
	a.handle(key{Name: "mouse", Btn: 32, X: startCol + 11, Y: screenY, Down: true})
	a.handle(key{Name: "mouse", Btn: 0, X: startCol + 11, Y: screenY, Down: false})

	sel := a.chatSelLocked()
	if sel == nil {
		t.Fatal("chat selection was not created")
	}
	got := extractChatSelection(a.m.TransPlain, sel)
	if got != "alpha beta" {
		t.Fatalf("extracted chat selection = %q, want %q", got, "alpha beta")
	}

	out.Reset()
	a.draw()
	if !strings.Contains(out.String(), "\x1b[7m") {
		t.Fatal("chat selection highlight missing from frame")
	}

	// Esc clears chat selection cleanly.
	a.handle(key{Name: "esc"})
	if a.chatSelLocked() != nil {
		t.Fatal("Esc did not clear chat selection")
	}
}

func TestChatSingleClickStillExpandsToolCard(t *testing.T) {
	var out bytes.Buffer
	a := &app{
		out:              &out,
		width:            80,
		height:           24,
		theme:            themes[0],
		editing:          true,
		follow:           true,
		inputFollow:      true,
		anchorIdx:        -1,
		histIdx:          -1,
		selAnchor:        -1,
		chatSelAnchorRow: -1,
	}
	a.m.Items = []Item{{Kind: itemTool, Name: "bash", Args: `{"command":"ls"}`, Output: "1\n2\n3\n4\n5\n6\n7\n8\n9\n10"}}
	a.draw()

	// Find a visible screen row owned by item 0.
	clickY := -1
	for r, own := range a.m.RowItem {
		if own == 0 {
			clickY = r + 1
			break
		}
	}
	if clickY < 0 {
		t.Fatal("no screen row owned by tool card")
	}
	a.handle(key{Name: "mouse", Btn: 0, X: 10, Y: clickY, Down: true})
	a.handle(key{Name: "mouse", Btn: 0, X: 10, Y: clickY, Down: false})
	if !a.m.Items[0].Expanded {
		t.Fatal("single click without drag did not expand tool card")
	}
}
