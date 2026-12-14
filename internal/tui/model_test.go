package tui

import "testing"

func TestResetDrawsTheSnapshot(t *testing.T) {
	var m Model
	m.reset(Snapshot{
		ID:      "s1",
		Project: "/p",
		Title:   "t",
		Mode:    "plan",
		Entries: []Entry{
			{Seq: 1, Kind: "user", Content: "do it"},
			{Seq: 2, Kind: "assistant", Reasoning: "thinking", Content: "on it", ToolCalls: []ToolCall{{ID: "c1", Function: Function{Name: "read", Arguments: `{"path":"a.go"}`}}}},
			{Seq: 3, Kind: "tool", ToolCallID: "c1", ToolName: "read", Content: "package a", ExitCode: ptr(0)},
		},
	})
	if m.ID != "s1" || m.Mode != "plan" || m.Title != "t" {
		t.Fatalf("header fields are %+v", m)
	}
	if len(m.Items) != 4 {
		t.Fatalf("got %d items, want 4: %+v", len(m.Items), m.Items)
	}
	if m.Items[3].Kind != itemTool || m.Items[3].Name != "read" {
		t.Fatalf("call row is %+v", m.Items[3])
	}
	if m.Items[3].Output != "package a" || m.Items[3].Running {
		t.Fatalf("call result is %+v", m.Items[3])
	}
}

func TestApplyStreamsIntoTheOpenRows(t *testing.T) {
	var m Model
	m.reset(Snapshot{ID: "s1"})
	m.apply(Event{Type: "delta", Data: []byte(`{"text":"hola"}`)})
	m.apply(Event{Type: "delta", Data: []byte(`{"text":" mundo"}`)})
	if len(m.Items) != 1 || m.Items[0].Text != "hola mundo" {
		t.Fatalf("deltas made %+v", m.Items)
	}
	if m.Items[0].Kind != itemAssistant {
		t.Fatalf("row kind is %v", m.Items[0].Kind)
	}
}

func TestApplyPermissionOpensAndClosesTheCard(t *testing.T) {
	var m Model
	m.reset(Snapshot{ID: "s1"})
	m.apply(Event{Type: "permission", Data: []byte(`{"id":"p1","tool":"bash","command":"git status","prefix":"git status"}`)})
	if m.Perm == nil || m.Perm.Command != "git status" {
		t.Fatalf("card is %+v", m.Perm)
	}
	m.apply(Event{Type: "permission_done", Data: []byte(`{"id":"p1","outcome":"once"}`)})
	if m.Perm != nil {
		t.Fatalf("card stayed open: %+v", m.Perm)
	}
}

func TestApplyResyncMovesTheStreamMark(t *testing.T) {
	var m Model
	m.apply(Event{Type: "delta", Seq: 7, Data: []byte(`{"text":"x"}`)})
	if m.LastSeq != 7 {
		t.Fatalf("mark is %d, want 7", m.LastSeq)
	}
}

func TestTurnStatesFoldOntoTheScreen(t *testing.T) {
	var m Model
	m.reset(Snapshot{ID: "s1", State: "deciding"})
	if m.Status != "waiting" {
		t.Fatalf("deciding reads %q", m.Status)
	}
	if got := statusLabel(m.Status); got != "WAITING" {
		t.Fatalf("label is %q", got)
	}
	m.apply(Event{Type: "status", Data: []byte(`{"state":"executing"}`)})
	if m.Status != "running" || statusLabel(m.Status) != "CODING" {
		t.Fatalf("executing reads %q/%q", m.Status, statusLabel(m.Status))
	}
}

func TestApplyDoneReturnsToIdle(t *testing.T) {
	m := Model{Status: "streaming", AnswerNow: true}
	m.apply(Event{Type: "done", Data: []byte(`{}`)})
	if m.Status != "idle" || m.AnswerNow {
		t.Fatalf("status %q answerNow %v", m.Status, m.AnswerNow)
	}
}

func ptr(n int) *int { return &n }
