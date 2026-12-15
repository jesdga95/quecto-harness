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

func TestApplyQuestionReadsAskIDAndQuestionsArray(t *testing.T) {
	var m Model
	m.reset(Snapshot{ID: "s1"})
	m.apply(Event{Type: "tool_call", Data: []byte(`{"id":"call_0","name":"ask_user_question","arguments":"{\"questions\":[{\"question\":\"Where should cache live?\",\"options\":[{\"label\":\"Memory\",\"description\":\"Fast\"},{\"label\":\"Disk\",\"description\":\"Persistent\"}]},{\"question\":\"Checks?\",\"multi_select\":true,\"options\":[{\"label\":\"gofmt\"},{\"label\":\"go vet\"}]}]}"}`)})
	m.apply(Event{Type: "question", Data: []byte(`{"id":"call_0","ask":"ask_3etqlsejbsig","index":0}`)})
	if m.Question == nil {
		t.Fatal("question card did not open")
	}
	if m.Question.ID != "ask_3etqlsejbsig" || m.Question.CallID != "call_0" {
		t.Fatalf("wrong ids: %+v", m.Question)
	}
	if m.Question.Ask != "Where should cache live?" || m.Question.Total != 2 {
		t.Fatalf("wrong question text/total: %+v", m.Question)
	}
	if len(m.Question.Options) != 2 || m.Question.Options[0].Label != "Memory" || m.Question.Options[1].Description != "Persistent" {
		t.Fatalf("wrong options: %+v", m.Question.Options)
	}

	// Second sub-question advances index and picks up multi_select.
	m.apply(Event{Type: "question", Data: []byte(`{"id":"call_0","ask":"ask_second","index":1}`)})
	if m.Question.ID != "ask_second" || m.Question.Ask != "Checks?" || !m.Question.Multi || len(m.Question.Options) != 2 {
		t.Fatalf("second question wrong: %+v", m.Question)
	}

	// Tool output closes the card.
	m.apply(Event{Type: "tool_output", Data: []byte(`{"id":"call_0","output":"Memory"}`)})
	if m.Question != nil {
		t.Fatalf("question card stayed open after tool_output: %+v", m.Question)
	}
}

func TestQuestionNavigationAndMultiSelectToggle(t *testing.T) {
	a := &app{editing: true}
	a.m.Question = &QuestionCard{
		ID:    "ask_1",
		Ask:   "Pick checks",
		Multi: true,
		Options: []QuestionOption{
			{Label: "gofmt"},
			{Label: "go vet"},
			{Label: "go test"},
		},
	}
	a.handle(key{Name: "down"})
	if a.m.QIdx != 1 {
		t.Fatalf("down did not move QIdx: %d", a.m.QIdx)
	}
	a.handle(key{Rune: ' '})
	if !a.m.QChosen[1] {
		t.Fatalf("space did not toggle option 1: %+v", a.m.QChosen)
	}
	a.handle(key{Name: "down"})
	a.handle(key{Rune: ' '})
	if !a.m.QChosen[1] || !a.m.QChosen[2] {
		t.Fatalf("multi-select state wrong: %+v", a.m.QChosen)
	}
}

func ptr(n int) *int { return &n }
