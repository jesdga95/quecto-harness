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
