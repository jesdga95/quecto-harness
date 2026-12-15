package tui

import (
	"strings"
	"testing"
)

func TestDrawerOpensOnDownAtBottomAndSwitchesTabs(t *testing.T) {
	a := &app{
		editing: true,
		follow:  true,
		histIdx: -1,
		theme:   themes[0],
	}
	a.m.Todos = []Todo{
		{Content: "Lint project", Status: "completed"},
		{Content: "Run tests", Status: "in_progress"},
	}
	a.m.children = []Child{
		{ID: "sub_1", Agent: "Reviewer", Title: "Audit PR", State: "idle"},
	}
	a.procs = []BackgroundProc{
		{ID: "proc_1", Command: "npm run dev", Status: "running"},
	}

	// Pressing Down at the bottom on an empty composer opens the drawer on Todos.
	a.handle(key{Name: "down"})
	if !a.drawer.Open || a.drawer.Tab != tabTodos {
		t.Fatalf("expected drawer open on Todos, got %+v", a.drawer)
	}

	// Render Todos tab.
	out := strip(strings.Join(renderDrawer(a.m, a.procs, a.drawer, 80, 2, themes[0]), "\n"))
	for _, want := range []string{"Todos 1/2", "Subagents", "Shells 1", "[✓] Lint project", "[▸] Run tests", "tabs ←/→"} {
		if !strings.Contains(out, want) {
			t.Fatalf("Todos drawer missing %q:\n%s", want, out)
		}
	}

	// Right arrow moves to Subagents; Ctrl+A toggles ShowInactive to reveal finished subagent.
	a.handle(key{Name: "right"})
	if a.drawer.Tab != tabSubagents {
		t.Fatalf("expected tabSubagents, got %v", a.drawer.Tab)
	}
	subOut := strip(strings.Join(renderDrawer(a.m, a.procs, a.drawer, 80, 2, themes[0]), "\n"))
	if !strings.Contains(subOut, "No active subagents") {
		t.Fatalf("expected empty active subagents hint:\n%s", subOut)
	}
	a.handle(key{Name: "ctrl-a"})
	subAll := strip(strings.Join(renderDrawer(a.m, a.procs, a.drawer, 80, 2, themes[0]), "\n"))
	if !strings.Contains(subAll, "Audit PR") {
		t.Fatalf("ctrl+a did not reveal inactive subagent:\n%s", subAll)
	}

	// Right arrow moves to Shells.
	a.handle(key{Name: "right"})
	if a.drawer.Tab != tabShells {
		t.Fatalf("expected tabShells, got %v", a.drawer.Tab)
	}
	shOut := strip(strings.Join(renderDrawer(a.m, a.procs, a.drawer, 80, 2, themes[0]), "\n"))
	if !strings.Contains(shOut, "npm run dev") {
		t.Fatalf("Shells drawer missing running proc:\n%s", shOut)
	}

	// Pressing Up at cursor 0 closes the drawer cleanly back to composer.
	a.handle(key{Name: "up"})
	if a.drawer.Open {
		t.Fatal("Up at cursor 0 did not close drawer")
	}
}

func TestDownWhileScrolledUpScrollsInsteadOfOpeningDrawer(t *testing.T) {
	a := &app{
		editing: true,
		follow:  false,
		histIdx: -1,
	}
	a.m.TotalRows = 40
	a.m.ViewRows = 10
	a.m.Scroll = 5
	a.handle(key{Name: "down"})
	if a.drawer.Open {
		t.Fatal("Down opened drawer while scrolled up")
	}
	if a.m.Scroll != 6 {
		t.Fatalf("Down while scrolled up did not scroll: %d", a.m.Scroll)
	}
}
