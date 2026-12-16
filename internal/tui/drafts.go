package tui

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"unicode/utf8"
)

// sessionDraft holds unsent composer state keyed by session ID so switching
// sessions or restarting the TUI preserves work in progress.
type sessionDraft struct {
	Input       string          `json:"input"`
	Cursor      int             `json:"cursor"`
	InputScroll int             `json:"input_scroll,omitempty"`
	Attachments []pendingAttach `json:"attachments,omitempty"`
	AttachSeq   int             `json:"attach_seq,omitempty"`
}

func (d sessionDraft) empty() bool {
	return d.Input == "" && len(d.Attachments) == 0
}

func loadDrafts(path string) map[string]sessionDraft {
	out := map[string]sessionDraft{}
	if path == "" {
		return out
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		return out
	}
	_ = json.Unmarshal(raw, &out)
	for id, d := range out {
		if d.empty() {
			delete(out, id)
		}
	}
	return out
}

func saveDraftsFile(path string, drafts map[string]sessionDraft) {
	if path == "" {
		return
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return
	}
	raw, err := json.MarshalIndent(drafts, "", "  ")
	if err != nil {
		return
	}
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, append(raw, '\n'), 0o600); err != nil {
		return
	}
	_ = os.Rename(tmp, path)
}

// hasDraft and draftPreview read a.drafts without taking a.mu because a.drafts
// is owned exclusively by the main event loop goroutine (which may already
// hold a.mu during draw()).
func (a *app) hasDraft(sessionID string) bool {
	if sessionID == "" {
		return false
	}
	d, ok := a.drafts[sessionID]
	return ok && !d.empty()
}

func (a *app) draftPreview(sessionID string) string {
	d := a.drafts[sessionID]
	return strings.TrimSpace(oneLine(d.Input))
}

// saveCurrentDraft snapshots the composer state for the currently open session
// and persists it to disk so drafts survive session switches and TUI restarts.
func (a *app) saveCurrentDraft() {
	a.mu.Lock()
	id := a.m.ID
	if id == "" {
		a.mu.Unlock()
		return
	}
	if a.drafts == nil {
		a.drafts = map[string]sessionDraft{}
	}
	d := sessionDraft{
		Input:       a.input,
		Cursor:      a.cursor,
		InputScroll: a.inputScroll,
		Attachments: append([]pendingAttach(nil), a.attachments...),
		AttachSeq:   a.attachSeq,
	}
	if d.empty() {
		delete(a.drafts, id)
	} else {
		a.drafts[id] = d
	}
	// Copy for atomic disk write outside lock.
	cp := make(map[string]sessionDraft, len(a.drafts))
	for k, v := range a.drafts {
		cp[k] = v
	}
	path := a.draftsPath
	a.mu.Unlock()
	saveDraftsFile(path, cp)
}

// restoreDraftLocked loads the saved draft for sessionID into the composer (or
// clears the composer when that session has none). Caller holds a.mu.
func (a *app) restoreDraftLocked(sessionID string) {
	d, ok := a.drafts[sessionID]
	if !ok || d.empty() {
		a.input = ""
		a.cursor = 0
		a.clearSelLocked()
		a.inputScroll = 0
		a.inputFollow = true
		a.attachments = nil
		a.attachSeq = 0
		a.histIdx = -1
		a.slashIdx = 0
		a.slashDismissed = false
		return
	}
	// Drop any attachment whose local file was removed since the draft was saved.
	var validAtt []pendingAttach
	for _, att := range d.Attachments {
		if _, err := os.Stat(att.Path); err == nil {
			validAtt = append(validAtt, att)
		}
	}
	a.input = d.Input
	a.cursor = clamp(d.Cursor, 0, utf8.RuneCountInString(d.Input))
	a.clearSelLocked()
	a.inputScroll = max(0, d.InputScroll)
	a.inputFollow = true
	a.attachments = validAtt
	a.attachSeq = d.AttachSeq
	if a.attachSeq < len(validAtt) {
		a.attachSeq = len(validAtt)
	}
	a.histIdx = -1
	a.slashIdx = 0
	a.slashDismissed = false
}

func (a *app) deleteDraft(sessionID string) {
	if sessionID == "" {
		return
	}
	a.mu.Lock()
	if a.drafts == nil {
		a.mu.Unlock()
		return
	}
	if _, ok := a.drafts[sessionID]; !ok {
		a.mu.Unlock()
		return
	}
	delete(a.drafts, sessionID)
	cp := make(map[string]sessionDraft, len(a.drafts))
	for k, v := range a.drafts {
		cp[k] = v
	}
	path := a.draftsPath
	a.mu.Unlock()
	saveDraftsFile(path, cp)
}
