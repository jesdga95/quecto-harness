package tui

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestDraftsPersistPerSessionAndAcrossRestarts(t *testing.T) {
	dir := t.TempDir()
	draftsPath := filepath.Join(dir, "tui-drafts.json")
	img := filepath.Join(dir, "shot.png")
	if err := os.WriteFile(img, []byte("png"), 0o600); err != nil {
		t.Fatal(err)
	}

	a := &app{
		draftsPath: draftsPath,
		drafts:     loadDrafts(draftsPath),
	}
	a.m.ID = "sess_A"
	a.input = "work in progress [Image 1]"
	a.cursor = 10
	a.inputScroll = 2
	a.attachments = []pendingAttach{{Tag: "[Image 1]", Name: "shot.png", Path: img, IsImage: true}}
	a.attachSeq = 1

	// Save session A's draft and switch to session B (no draft -> empty composer).
	a.saveCurrentDraft()
	a.mu.Lock()
	a.m.ID = "sess_B"
	a.restoreDraftLocked("sess_B")
	a.mu.Unlock()
	if a.input != "" || a.cursor != 0 || len(a.attachments) != 0 {
		t.Fatalf("switching to clean session B did not clear composer: input=%q cur=%d att=%d", a.input, a.cursor, len(a.attachments))
	}

	// Switch back to session A -> exact text, cursor, scroll and attachment restored.
	a.mu.Lock()
	a.m.ID = "sess_A"
	a.restoreDraftLocked("sess_A")
	a.mu.Unlock()
	if a.input != "work in progress [Image 1]" || a.cursor != 10 || a.inputScroll != 2 || len(a.attachments) != 1 {
		t.Fatalf("draft for sess_A not restored: input=%q cur=%d scroll=%d att=%+v", a.input, a.cursor, a.inputScroll, a.attachments)
	}

	// Simulate restarting the TUI cleanly from disk.
	b := &app{
		draftsPath: draftsPath,
		drafts:     loadDrafts(draftsPath),
	}
	b.mu.Lock()
	b.restoreDraftLocked("sess_A")
	b.mu.Unlock()
	if b.input != "work in progress [Image 1]" || b.cursor != 10 || len(b.attachments) != 1 {
		t.Fatalf("restarted TUI lost persisted draft: input=%q cur=%d att=%+v", b.input, b.cursor, b.attachments)
	}

	// Deleting the draft removes it from memory and disk.
	b.deleteDraft("sess_A")
	if b.hasDraft("sess_A") || len(loadDrafts(draftsPath)) != 0 {
		t.Fatal("deleteDraft did not remove draft from disk")
	}
}

func TestSessionSwitcherMarksDraftedSessions(t *testing.T) {
	a := &app{
		drafts: map[string]sessionDraft{
			"sess_new": {Input: "check the build log"},
		},
		sessions: []Session{
			{ID: "sess_new", Title: "", Messages: 0},
			{ID: "sess_old", Title: "Fix scroll", Messages: 4},
		},
	}
	items := a.sessionItems()
	if len(items) != 3 {
		t.Fatalf("expected 3 items (+ New + 2 sessions), got %d", len(items))
	}
	if !strings.Contains(items[1].Name, "check the build log") || !strings.Contains(items[1].Badge, "draft") {
		t.Fatalf("drafted new session not shown with preview/badge: %+v", items[1])
	}
	if strings.Contains(items[2].Badge, "draft") {
		t.Fatalf("clean session wrongly marked as draft: %+v", items[2])
	}

	// Drawing the session switcher while a draft exists must never deadlock.
	var out strings.Builder
	a.out = &out
	a.width, a.height = 80, 24
	a.theme = themes[0]
	a.pick = true
	a.pickKind = ""
	a.draw()
	if !strings.Contains(strip(out.String()), "check the build log") {
		t.Fatalf("drawn session switcher missing draft preview")
	}
}
