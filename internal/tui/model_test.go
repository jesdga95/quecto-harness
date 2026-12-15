package tui

import (
	"strings"
	"testing"
)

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

func TestQuestionLocksInputUntilTypeYourOwnIsSelected(t *testing.T) {
	a := &app{editing: true}
	a.m.Question = &QuestionCard{
		ID:  "ask_1",
		Ask: "Pick one",
		Options: []QuestionOption{
			{Label: "Alpha"},
			{Label: "Beta"},
		},
	}
	// Typing while on a regular option must not pollute input or unlock custom mode.
	a.handle(key{Rune: 'x'})
	if a.input != "" || a.m.QCustom {
		t.Fatalf("input was not locked on regular option: input=%q custom=%v", a.input, a.m.QCustom)
	}
	// Move down to the "Type your own answer" option (index 2) and press Enter.
	a.handle(key{Name: "down"})
	a.handle(key{Name: "down"})
	if a.m.QIdx != 2 {
		t.Fatalf("expected QIdx=2 for custom option, got %d", a.m.QIdx)
	}
	a.handle(key{Name: "enter"})
	if !a.m.QCustom {
		t.Fatal("Enter on Type your own answer did not unlock custom mode")
	}
	// Now typing works, and Esc returns cleanly to the options list.
	a.handle(key{Rune: 'o'})
	a.handle(key{Rune: 'k'})
	if a.input != "ok" {
		t.Fatalf("custom answer typing failed: %q", a.input)
	}
	a.handle(key{Name: "esc"})
	if a.m.QCustom || a.input != "" {
		t.Fatalf("Esc did not exit custom answer mode: custom=%v input=%q", a.m.QCustom, a.input)
	}
}

func TestStatusEntryDecodesContentAndCoalescesRepeats(t *testing.T) {
	var m Model
	m.reset(Snapshot{ID: "s1"})
	// Empty status_entry must never leave a blank row.
	m.apply(Event{Type: "status_entry", Data: []byte(`{"content":"   "}`)})
	if len(m.Items) != 0 {
		t.Fatalf("empty status entry added an item: %+v", m.Items)
	}
	for i := 0; i < 5; i++ {
		m.apply(Event{Type: "status_entry", Data: []byte(`{"content":"The model server failed: busy"}`)})
	}
	if len(m.Items) != 1 || m.Items[0].Repeat != 5 || m.Items[0].Text != "The model server failed: busy" {
		t.Fatalf("expected 1 coalesced status item (x5), got %+v", m.Items)
	}
	lines := itemLines(m.Items[0], 80, 0, themes[0])
	if len(lines) == 0 || !strings.Contains(strip(lines[0]), "(x5)") {
		t.Fatalf("rendered status line missing repeat count: %q", lines)
	}
}

func TestStreamErrorNoticeClearsOnProgress(t *testing.T) {
	var m Model
	m.reset(Snapshot{ID: "s1"})
	m.apply(Event{Type: "error", Data: []byte(`{"message":"temporary failure"}`)})
	if !m.NoticeErr || m.Notice != "temporary failure" {
		t.Fatalf("expected error notice, got %q err=%v", m.Notice, m.NoticeErr)
	}
	m.apply(Event{Type: "delta", Data: []byte(`{"text":"recovered"}`)})
	if m.Notice != "" || m.NoticeErr {
		t.Fatalf("error notice stayed stuck after delta: %q err=%v", m.Notice, m.NoticeErr)
	}
}

func TestDoneEventAttachesTurnFooterToAssistantReply(t *testing.T) {
	var m Model
	m.reset(Snapshot{ID: "s1", Mode: "execute", Model: "alpha-12b"})
	m.apply(Event{Type: "delta", Data: []byte(`{"text":"all done"}`)})
	m.apply(Event{Type: "done", Data: []byte(`{"model":"alpha-12b","ms":4200,"tok_per_s":88.4}`)})
	if len(m.Items) != 1 || m.Items[0].Footer == nil {
		t.Fatalf("expected turn footer on assistant item, got %+v", m.Items)
	}
	f := m.Items[0].Footer
	if f.Model != "alpha-12b" || f.Ms != 4200 || f.TokPerS != 88.4 || f.At.IsZero() {
		t.Fatalf("unexpected footer values: %+v", f)
	}
}

func ptr(n int) *int { return &n }
