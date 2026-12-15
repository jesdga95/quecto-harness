package tui

import "testing"

func TestThemePickAppliesWithoutANotice(t *testing.T) {
	a := &app{theme: themes[0]}
	a.openThemes()
	if a.pickIdx != 0 {
		t.Fatalf("the window opens on %d", a.pickIdx)
	}
	a.pickIdx = 1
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
	if items := a.pickItems(); len(items) != 1 || items[0].Name != "New session" {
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

func TestScrollAnchorsOnTheTopItem(t *testing.T) {
	a := &app{}
	a.m.Items = []Item{{Kind: itemAssistant, Text: "a", Seq: 4}, {Kind: itemAssistant, Text: "b", Seq: 9}}
	a.m.RowItem = []int{0, 0, -1, 1, 1}
	a.m.Scroll = 3
	a.scroll(0)
	if a.anchor != 9 || a.anchorIdx != 1 || a.anchorOff != 0 {
		t.Fatalf("anchor %d/%d off %d", a.anchor, a.anchorIdx, a.anchorOff)
	}
	if a.follow {
		t.Fatal("scrolling kept follow on")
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
