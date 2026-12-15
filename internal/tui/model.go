package tui

import (
	"encoding/json"
	"fmt"
	"strings"
)

// ItemKind is what one transcript row is.
type ItemKind int

const (
	itemUser ItemKind = iota
	itemAssistant
	itemReasoning
	itemTool
	itemPermission
	itemStatus
	itemCompaction
	itemProc
	itemReport
)

// Item is one transcript row. Tool rows carry the call beside its output.
type Item struct {
	Kind      ItemKind
	ID        string
	Seq       int64
	Text      string
	Name      string
	Args      string
	Output    string
	Exit      *int
	Truncated bool
	Running   bool
	Outcome   string
	Agent     string
	Steer     bool
	Expanded  bool
}

// QuestionCard is one waiting ask_user_question call.
type QuestionCard struct {
	ID     string
	Ask    string
	Index  int
	Option []string
}

// Model is everything the screen draws. It changes from stream frames alone.
type Model struct {
	ID         string
	Project    string
	Title      string
	Mode       string
	Status     string
	Agent      string
	Model      string
	Effort     string
	Items      []Item
	RowItem    []int
	Owner      []int
	Anchor     int64
	AnchorIdx  int
	AnchorOff  int
	Todos      []Todo
	Steers     []Steer
	Perm       *Pending
	Question   *QuestionCard
	Connection bool
	Notice     string
	LastSeq    int64
	Scroll     int
	Follow     bool
	BoxTop     int
	BoxRows    int
	CursorRow  int
	CursorCol  int
	PermIdx    int
	QIdx       int
	Fill       int
	NCtx       int
	AnswerNow  bool
	Compact    bool
	children   []Child
}

// reset replaces the whole model with a snapshot.
func (m *Model) reset(s Snapshot) {
	m.ID = s.ID
	m.Project = s.Project
	m.Title = s.Title
	m.Mode = s.Mode
	m.Status = turnStatus(s.State)
	m.Model = s.Model
	m.Effort = s.Effort
	m.Fill = s.Fill
	m.NCtx = s.NCtx
	m.Todos = s.Todos
	m.Steers = s.Steers
	m.children = s.Children
	m.Compact = s.Compactable
	m.LastSeq = s.LastSeq
	m.Items = nil
	m.Perm = nil
	m.Question = nil
	m.PermIdx, m.QIdx = 0, 0
	m.Connection = true
	m.AnswerNow = s.Reply != nil && s.Reply.AnswerNow
	for _, p := range s.Pending {
		p := p
		m.Perm = &p
	}
	if s.Question != nil {
		m.question(s.Question, s.Entries)
	}
	for _, e := range s.Entries {
		m.entry(e)
	}
	if s.Reply != nil && (s.Reply.Content != "" || s.Reply.Reasoning != "") {
		m.Items = append(m.Items, Item{Kind: itemAssistant, Text: s.Reply.Content})
		if s.Reply.Reasoning != "" {
			m.Items[len(m.Items)-1].Text = s.Reply.Reasoning + "\n" + s.Reply.Content
		}
	}
	m.clampScroll()
}

func (m *Model) entry(e Entry) {
	switch e.Kind {
	case "user":
		text := e.Content
		for _, a := range e.Attachments {
			if a.Refused != "" {
				text += fmt.Sprintf("\n[%s not sent: %s]", a.Path, a.Refused)
			} else {
				text += "\n[" + a.Path + "]"
			}
		}
		if text != "" {
			m.Items = append(m.Items, Item{Kind: itemUser, ID: fmt.Sprint("u", e.Seq), Seq: int64(e.Seq), Text: text, Agent: e.From, Steer: boolMeta(e.Meta, "steer")})
		}
	case "assistant":
		if e.Reasoning != "" {
			m.Items = append(m.Items, Item{Kind: itemReasoning, ID: fmt.Sprint("r", e.Seq), Seq: int64(e.Seq), Text: e.Reasoning})
		}
		if e.Content != "" {
			m.Items = append(m.Items, Item{Kind: itemAssistant, ID: fmt.Sprint("a", e.Seq), Seq: int64(e.Seq), Text: e.Content})
		}
		for i, c := range e.ToolCalls {
			id := c.ID
			if id == "" {
				id = fmt.Sprintf("call_%d_%d", e.Seq, i)
			}
			m.Items = append(m.Items, Item{Kind: itemTool, ID: id, Seq: int64(e.Seq), Name: c.Function.Name, Args: c.Function.Arguments, Running: true})
		}
	case "tool":
		if e.Permission != nil && e.Permission.Decision != "" && !silentDecision(e.Permission.Decision) {
			m.Items = append(m.Items, Item{Kind: itemPermission, ID: "perm" + e.Permission.ID, Text: e.Permission.Command, Name: e.Permission.Tool, Outcome: e.Permission.Decision})
		}
		if i := m.findTool(e.ToolCallID); i >= 0 {
			m.Items[i].Output = e.Content
			m.Items[i].Exit = e.ExitCode
			m.Items[i].Truncated = e.Truncated
			m.Items[i].Running = false
			return
		}
		m.Items = append(m.Items, Item{Kind: itemTool, ID: e.ToolCallID, Seq: int64(e.Seq), Name: e.ToolName, Output: e.Content, Exit: e.ExitCode, Truncated: e.Truncated})
	case "compaction":
		before, after := countMeta(e.Meta, "before"), countMeta(e.Meta, "after")
		m.Items = append(m.Items, Item{Kind: itemCompaction, ID: fmt.Sprint("c", e.Seq), Seq: int64(e.Seq), Text: fmt.Sprintf("Compacted %d messages into %d. %s", before, after, e.Content)})
	case "status":
		m.Items = append(m.Items, Item{Kind: itemStatus, ID: fmt.Sprint("s", e.Seq), Seq: int64(e.Seq), Text: e.Content})
	}
}

// turnStatus folds the engine's states onto the ones the screen names.
func turnStatus(s string) string {
	switch s {
	case "preflight":
		return "thinking"
	case "deciding":
		return "waiting"
	case "executing":
		return "running"
	case "final":
		return "streaming"
	case "stopped", "failed", "":
		return "idle"
	}
	return s
}

func (m *Model) findTool(id string) int {
	if id == "" {
		return -1
	}
	for i := len(m.Items) - 1; i >= 0; i-- {
		if m.Items[i].Kind == itemTool && m.Items[i].ID == id {
			return i
		}
	}
	return -1
}

// apply folds one stream frame into the model.
func (m *Model) apply(ev Event) {
	if ev.Seq > m.LastSeq {
		m.LastSeq = ev.Seq
	}
	switch ev.Type {
	case "delta":
		var e struct {
			Text string `json:"text"`
		}
		json.Unmarshal(ev.Data, &e)
		m.appendAssistant(e.Text)
	case "reasoning":
		var e struct {
			Text string `json:"text"`
		}
		json.Unmarshal(ev.Data, &e)
		m.appendReasoning(e.Text)
	case "answer_now":
		var e struct {
			Available bool `json:"available"`
		}
		json.Unmarshal(ev.Data, &e)
		m.AnswerNow = e.Available
	case "tool_call":
		var e struct {
			ID        string `json:"id"`
			Name      string `json:"name"`
			Arguments string `json:"arguments"`
		}
		json.Unmarshal(ev.Data, &e)
		// The arguments stream in as fragments of the same call, so the id
		// appends to the row it already opened.
		if i := m.findTool(e.ID); i >= 0 {
			m.Items[i].Args += e.Arguments
			if e.Name != "" {
				m.Items[i].Name = e.Name
			}
			return
		}
		m.Items = append(m.Items, Item{Kind: itemTool, ID: e.ID, Name: e.Name, Args: e.Arguments, Running: true})
	case "tool_start":
		var e struct {
			ID   string `json:"id"`
			Name string `json:"name"`
		}
		json.Unmarshal(ev.Data, &e)
		if i := m.findTool(e.ID); i >= 0 {
			m.Items[i].Running = true
			m.Items[i].Name = e.Name
		}
	case "tool_output":
		var e struct {
			ID        string          `json:"id"`
			Output    string          `json:"output"`
			ExitCode  *int            `json:"exit_code"`
			Truncated bool            `json:"truncated"`
			Meta      json.RawMessage `json:"meta"`
		}
		json.Unmarshal(ev.Data, &e)
		if i := m.findTool(e.ID); i >= 0 {
			m.Items[i].Output = e.Output
			m.Items[i].Exit = e.ExitCode
			m.Items[i].Truncated = e.Truncated
			m.Items[i].Running = false
		}
	case "permission":
		var e Pending
		json.Unmarshal(ev.Data, &e)
		m.Perm = &e
		m.PermIdx = 0
	case "permission_done":
		var e struct {
			ID      string `json:"id"`
			Outcome string `json:"outcome"`
		}
		json.Unmarshal(ev.Data, &e)
		if m.Perm != nil && m.Perm.ID == e.ID {
			m.Perm = nil
		}
		for i := len(m.Items) - 1; i >= 0; i-- {
			if m.Items[i].Kind == itemPermission {
				m.Items[i].Outcome = e.Outcome
				break
			}
		}
	case "question":
		var e struct {
			ID    string `json:"id"`
			Ask   string `json:"ask"`
			Index int    `json:"index"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Question = &QuestionCard{ID: e.ID, Ask: e.Ask, Index: e.Index}
		m.QIdx = 0
	case "usage":
		var e struct {
			Fill int `json:"fill"`
			NCtx int `json:"n_ctx"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Fill, m.NCtx = e.Fill, e.NCtx
	case "status":
		var e struct {
			State string `json:"state"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Status = turnStatus(e.State)
	case "status_entry":
		var e struct {
			Text string `json:"text"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Items = append(m.Items, Item{Kind: itemStatus, Text: e.Text})
	case "title":
		var e struct {
			Title string `json:"title"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Title = e.Title
	case "todos":
		var e struct {
			Todos []Todo `json:"todos"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Todos = e.Todos
	case "queued":
		var e struct {
			Steers []Steer `json:"steers"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Steers = e.Steers
	case "message":
		var e struct {
			Seq   int64  `json:"seq"`
			Text  string `json:"text"`
			From  string `json:"from"`
			Steer bool   `json:"steer"`
		}
		json.Unmarshal(ev.Data, &e)
		// A message this terminal sent is already a row, so the frame only
		// gives it its stored seq back.
		for i := len(m.Items) - 1; i >= 0; i-- {
			if m.Items[i].Kind == itemUser && m.Items[i].Seq == 0 && m.Items[i].Text == e.Text {
				m.Items[i].Seq = e.Seq
				m.Items[i].Steer = e.Steer
				return
			}
		}
		m.Items = append(m.Items, Item{Kind: itemUser, Seq: e.Seq, Text: e.Text, Agent: e.From, Steer: e.Steer})
	case "compacted":
		var e struct {
			Before  int    `json:"before"`
			After   int    `json:"after"`
			Summary string `json:"summary"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Items = append(m.Items, Item{Kind: itemCompaction, Text: fmt.Sprintf("Compacted %d messages into %d. %s", e.Before, e.After, e.Summary)})
	case "error":
		var e struct {
			Message string `json:"message"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Notice = e.Message
	case "done":
		m.Status = "idle"
		m.AnswerNow = false
	case "connection":
		var e struct {
			Connected bool `json:"connected"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Connection = e.Connected
	case "proc_start", "proc_output", "proc_end":
		m.proc(ev)
	case "child":
		m.child(ev)
	}
	m.clampScroll()
}

func (m *Model) appendAssistant(text string) {
	if n := len(m.Items); n > 0 && m.Items[n-1].Kind == itemAssistant {
		m.Items[n-1].Text += text
		return
	}
	m.Items = append(m.Items, Item{Kind: itemAssistant, Text: text})
}

func (m *Model) appendReasoning(text string) {
	if n := len(m.Items); n > 0 && m.Items[n-1].Kind == itemReasoning {
		m.Items[n-1].Text += text
		return
	}
	m.Items = append(m.Items, Item{Kind: itemReasoning, Text: text})
}

func (m *Model) question(q *Question, entries []Entry) {
	card := &QuestionCard{ID: q.ID, Index: q.Index}
	m.Question = card
	m.Note("")
}

// Note appends a line from the harness to the transcript.
func (m *Model) Note(text string) {
	if text != "" {
		m.Items = append(m.Items, Item{Kind: itemStatus, Text: text})
	}
}

func (m *Model) proc(ev Event) {
	var e struct {
		ID       string   `json:"id"`
		Status   string   `json:"status"`
		ExitCode *int     `json:"exitCode"`
		Lines    []string `json:"lines"`
	}
	json.Unmarshal(ev.Data, &e)
	switch ev.Type {
	case "proc_start":
		m.Items = append(m.Items, Item{Kind: itemProc, ID: e.ID, Text: "started", Running: true})
	case "proc_output":
		for i := len(m.Items) - 1; i >= 0; i-- {
			if m.Items[i].Kind == itemProc && m.Items[i].ID == e.ID {
				m.Items[i].Output += strings.Join(e.Lines, "\n") + "\n"
				break
			}
		}
	case "proc_end":
		for i := len(m.Items) - 1; i >= 0; i-- {
			if m.Items[i].Kind == itemProc && m.Items[i].ID == e.ID {
				m.Items[i].Running = false
				m.Items[i].Outcome = e.Status
				m.Items[i].Exit = e.ExitCode
				break
			}
		}
	}
}

func (m *Model) child(ev Event) {
	var e struct {
		Session string `json:"session"`
		Agent   string `json:"agent"`
		Title   string `json:"title"`
		Status  string `json:"status"`
	}
	json.Unmarshal(ev.Data, &e)
	if e.Session == "" {
		return
	}
	for i := range m.children {
		if m.children[i].ID == e.Session {
			m.children[i].State = e.Status
			return
		}
	}
	m.children = append(m.children, Child{ID: e.Session, Agent: e.Agent, Title: e.Title, State: e.Status})
}

func (m *Model) clampScroll() {
	max := len(m.Items) - m.pageRows()
	if max < 0 {
		max = 0
	}
	if m.Scroll > max {
		m.Scroll = max
	}
	if m.Scroll < 0 {
		m.Scroll = 0
	}
}

func (m *Model) pageRows() int { return 40 }

func silentDecision(d string) bool {
	switch d {
	case "allow", "allowed", "once":
		return false
	}
	return false
}

func boolMeta(meta map[string]any, key string) bool {
	if meta == nil {
		return false
	}
	v, _ := meta[key].(bool)
	return v
}

func countMeta(meta map[string]any, key string) int {
	if meta == nil {
		return 0
	}
	v, _ := meta[key].(float64)
	return int(v)
}
