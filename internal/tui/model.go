package tui

import (
	"encoding/json"
	"fmt"
	"strings"
	"time"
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

// TurnFooter holds completion stats attached to the final reply of a turn.
type TurnFooter struct {
	Mode    string
	Model   string
	Ms      int64
	TokPerS float64
	At      time.Time
}

// Item is one transcript row. Tool rows carry the call beside its output.
type Item struct {
	Kind        ItemKind
	ID          string
	Seq         int64
	Text        string
	Name        string
	Args        string
	Output      string
	Exit        *int
	Truncated   bool
	Running     bool
	Outcome     string
	Agent       string
	Steer       bool
	Expanded    bool
	Repeat      int
	Attachments []Attachment
	Footer      *TurnFooter
}

// queueHit maps a 1-based screen row range to an index in m.Steers so clicking
// a queued prompt card opens its action modal.
type queueHit struct {
	Top   int
	Bot   int
	Index int
}

// QuestionCard is one waiting ask_user_question or exit_plan_mode call.
type QuestionCard struct {
	ID      string
	CallID  string
	Ask     string
	Index   int
	Total   int
	Multi   bool
	Plan    bool
	Options []QuestionOption
}

// itemCacheEntry caches the rendered rows of one transcript item so scrolling,
// typing and live streaming never re-parse markdown or re-wrap hundreds of
// unchanged historical items on every frame.
type itemCacheEntry struct {
	kind      ItemKind
	w         int
	theme     string
	verbosity string
	textLen   int
	argsLen   int
	outLen    int
	attLen    int
	expanded  bool
	running   bool
	repeat    int
	outcome   string
	hasFoot   bool
	footAge   string
	phase     int
	rows      []string
}

// Model is everything the screen draws. It changes from stream frames and
// harness state reads.
type Model struct {
	ID           string
	Project      string
	Title        string
	Mode         string
	Status       string
	Agent        string
	Model        string
	Effort       string
	Permissions  string
	Toolset      string
	Verbosity    string
	Branch       string
	Dirty        bool
	MCPCount     int
	MCPRunning   int
	RunningProcs int
	Version      string
	SessionCount int
	Banner       []string

	Items         []Item
	itemCache     []itemCacheEntry
	RowItem       []int
	Owner         []int
	TransPlain    []string
	ChatSel       *chatSelRange
	HeaderRows    int
	TotalRows     int
	ViewRows      int
	AnchorIdx     int
	AnchorOff     int
	Todos         []Todo
	Steers        []Steer
	QueueHits     []queueHit
	PendingAttach []pendingAttach
	Perm          *Pending
	Question      *QuestionCard
	Connection    bool
	Notice        string
	NoticeErr     bool
	LastSeq       int64
	Scroll        int
	Follow        bool
	BoxTop        int
	BoxRows       int
	DockTop       int
	DockRows      int
	StripRow      int
	CursorRow     int
	CursorCol     int
	CursorVisible bool
	InputScroll   int
	InputFollow   bool
	InputTotal    int
	InputVis      int
	InputSelStart int
	InputSelEnd   int
	PermIdx       int
	QIdx          int
	QChosen       map[int]bool
	QCustom       bool
	Fill          int
	NCtx          int
	Breakdown     *Breakdown
	CompactAt     float64
	AnswerNow     bool
	Compact       bool
	children      []Child
}

// reset replaces the session portion of the model with a snapshot while
// keeping harness-level metadata such as git branch, MCP counts and version.
func (m *Model) reset(s Snapshot) {
	m.ID = s.ID
	m.Project = s.Project
	m.Title = s.Title
	m.Mode = s.Mode
	m.Status = turnStatus(s.State)
	m.Model = s.Model
	m.Effort = s.Effort
	if s.Toolset != "" {
		m.Toolset = s.Toolset
	}
	m.Fill = s.Fill
	m.NCtx = s.NCtx
	m.Breakdown = s.Breakdown
	m.Todos = s.Todos
	m.Steers = s.Steers
	m.children = s.Children
	m.Compact = s.Compactable
	m.LastSeq = s.LastSeq
	m.Items = nil
	m.itemCache = nil
	m.RunningProcs = 0
	m.Perm = nil
	m.Question = nil
	m.PermIdx, m.QIdx = 0, 0
	m.QChosen = nil
	m.QCustom = false
	m.Connection = true
	m.AnswerNow = s.Reply != nil && s.Reply.AnswerNow
	for _, p := range s.Pending {
		p := p
		m.Perm = &p
	}
	for _, e := range s.Entries {
		m.entry(e)
	}
	if s.Question != nil {
		m.question(s.Question, s.Entries)
	}
	if s.Reply != nil {
		if s.Reply.Reasoning != "" {
			m.Items = append(m.Items, Item{Kind: itemReasoning, Text: s.Reply.Reasoning})
		}
		if s.Reply.Content != "" {
			m.Items = append(m.Items, Item{Kind: itemAssistant, Text: s.Reply.Content})
		}
	}
}

func (m *Model) entry(e Entry) {
	switch e.Kind {
	case "user":
		text := e.Content
		if text != "" || len(e.Attachments) > 0 {
			m.Items = append(m.Items, Item{
				Kind:        itemUser,
				ID:          fmt.Sprint("u", e.Seq),
				Seq:         int64(e.Seq),
				Text:        text,
				Agent:       e.From,
				Steer:       boolMeta(e.Meta, "steer"),
				Attachments: e.Attachments,
			})
		}
	case "assistant":
		if e.Reasoning != "" {
			m.Items = append(m.Items, Item{Kind: itemReasoning, ID: fmt.Sprint("r", e.Seq), Seq: int64(e.Seq), Text: e.Reasoning})
		}
		if e.Content != "" {
			m.Items = append(m.Items, Item{
				Kind:   itemAssistant,
				ID:     fmt.Sprint("a", e.Seq),
				Seq:    int64(e.Seq),
				Text:   e.Content,
				Footer: turnFooterFromMeta(e.Meta, e.At, m.Mode, m.Model),
			})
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
			permID := fmt.Sprintf("perm_%d_%s", e.Seq, e.Permission.ID)
			m.Items = append(m.Items, Item{Kind: itemPermission, ID: permID, Seq: int64(e.Seq), Text: e.Permission.Command, Name: e.Permission.Tool, Outcome: e.Permission.Decision})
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
		label := "Compacted conversation"
		if before > 0 && after > 0 {
			label = fmt.Sprintf("Compacted %s -> %s tokens", fmtTokens(before), fmtTokens(after))
		}
		if s := oneLine(e.Content); s != "" {
			label += " · " + s
		}
		m.Items = append(m.Items, Item{Kind: itemCompaction, ID: fmt.Sprint("c", e.Seq), Seq: int64(e.Seq), Text: label})
	case "status":
		m.appendStatus(fmt.Sprint("s", e.Seq), int64(e.Seq), e.Content, "")
	case "error":
		m.appendStatus(fmt.Sprint("e", e.Seq), int64(e.Seq), e.Content, "error")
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
		m.clearErrorNotice()
		m.appendAssistant(e.Text)
	case "reasoning":
		var e struct {
			Text string `json:"text"`
		}
		json.Unmarshal(ev.Data, &e)
		m.clearErrorNotice()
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
		m.clearErrorNotice()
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
		if m.Question != nil && (m.Question.CallID == "" || m.Question.CallID == e.ID) {
			m.Question = nil
			m.QChosen = nil
			m.QCustom = false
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
		// The SSE frame names the tool call in "id" and the open question id
		// to POST answers to in "ask".
		var e struct {
			ID    string `json:"id"`
			Ask   string `json:"ask"`
			Index int    `json:"index"`
		}
		json.Unmarshal(ev.Data, &e)
		askID := e.Ask
		callID := e.ID
		if askID == "" {
			askID = e.ID
		}
		card := &QuestionCard{ID: askID, CallID: callID, Index: e.Index}
		fillQuestionFromItems(card, m.Items)
		m.Question = card
		m.QIdx = 0
		m.QChosen = nil
		m.QCustom = false
	case "question_done":
		m.Question = nil
		m.QChosen = nil
		m.QCustom = false
	case "usage":
		var e struct {
			Fill      int        `json:"fill"`
			NCtx      int        `json:"n_ctx"`
			Breakdown *Breakdown `json:"breakdown"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Fill, m.NCtx = e.Fill, e.NCtx
		if e.Breakdown != nil {
			m.Breakdown = e.Breakdown
		}
	case "status":
		var e struct {
			State string `json:"state"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Status = turnStatus(e.State)
	case "status_entry":
		var e struct {
			Content string `json:"content"`
			Text    string `json:"text"`
		}
		json.Unmarshal(ev.Data, &e)
		txt := e.Content
		if txt == "" {
			txt = e.Text
		}
		m.appendStatus("", ev.Seq, txt, "")
	case "title":
		var e struct {
			Title string `json:"title"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Title = e.Title
	case "mode":
		var e struct {
			Mode string `json:"mode"`
		}
		json.Unmarshal(ev.Data, &e)
		if e.Mode != "" {
			m.Mode = e.Mode
		}
	case "effort":
		var e struct {
			Effort string `json:"effort"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Effort = e.Effort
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
		label := "Compacted conversation"
		if e.Before > 0 && e.After > 0 {
			label = fmt.Sprintf("Compacted %s -> %s tokens", fmtTokens(e.Before), fmtTokens(e.After))
		}
		if s := oneLine(e.Summary); s != "" {
			label += " · " + s
		}
		m.Items = append(m.Items, Item{Kind: itemCompaction, Text: label})
	case "error":
		var e struct {
			Message string `json:"message"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Notice = e.Message
		m.NoticeErr = true
	case "done":
		var e struct {
			Model   string  `json:"model"`
			Ms      int64   `json:"ms"`
			TokPerS float64 `json:"tok_per_s"`
		}
		json.Unmarshal(ev.Data, &e)
		m.Status = "idle"
		m.AnswerNow = false
		m.Question = nil
		m.clearErrorNotice()
		modelName := e.Model
		if modelName == "" {
			modelName = m.Model
		}
		// Attach completion telemetry to the last assistant reply of this turn.
		for i := len(m.Items) - 1; i >= 0; i-- {
			if m.Items[i].Kind == itemUser {
				break
			}
			if m.Items[i].Kind == itemAssistant {
				m.Items[i].Footer = &TurnFooter{
					Mode:    nonEmpty(m.Mode, "execute"),
					Model:   modelName,
					Ms:      e.Ms,
					TokPerS: e.TokPerS,
					At:      time.Now(),
				}
				break
			}
		}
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
}

func (m *Model) clearErrorNotice() {
	if m.NoticeErr {
		m.Notice = ""
		m.NoticeErr = false
	}
}

func (m *Model) appendStatus(id string, seq int64, text, outcome string) {
	text = strings.TrimSpace(text)
	if text == "" {
		return
	}
	if n := len(m.Items); n > 0 && m.Items[n-1].Kind == itemStatus && m.Items[n-1].Text == text && m.Items[n-1].Outcome == outcome {
		if m.Items[n-1].Repeat < 2 {
			m.Items[n-1].Repeat = 2
		} else {
			m.Items[n-1].Repeat++
		}
		return
	}
	m.Items = append(m.Items, Item{Kind: itemStatus, ID: id, Seq: seq, Text: text, Outcome: outcome, Repeat: 1})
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
	card := &QuestionCard{
		ID:      q.ID,
		CallID:  q.CallID,
		Ask:     q.Text,
		Index:   q.Index,
		Multi:   q.Multi,
		Options: q.Options,
	}
	fillQuestionFromItems(card, m.Items)
	if card.Ask == "" || len(card.Options) == 0 {
		for i := len(entries) - 1; i >= 0; i-- {
			for _, tc := range entries[i].ToolCalls {
				if (q.CallID != "" && tc.ID == q.CallID) || tc.Function.Name == "ask_user_question" || tc.Function.Name == "exit_plan_mode" {
					applyQuestionTool(card, tc.Function.Name, tc.Function.Arguments)
					break
				}
			}
			if card.Ask != "" && len(card.Options) > 0 {
				break
			}
		}
	}
	m.Question = card
	m.QIdx = 0
	m.QChosen = nil
	m.QCustom = false
}

func fillQuestionFromItems(card *QuestionCard, items []Item) {
	if card.CallID != "" {
		for i := len(items) - 1; i >= 0; i-- {
			if items[i].Kind == itemTool && items[i].ID == card.CallID {
				applyQuestionTool(card, items[i].Name, items[i].Args)
				return
			}
		}
	}
	for i := len(items) - 1; i >= 0; i-- {
		if items[i].Kind == itemTool && (items[i].Name == "ask_user_question" || items[i].Name == "exit_plan_mode") {
			applyQuestionTool(card, items[i].Name, items[i].Args)
			return
		}
	}
}

func applyQuestionTool(card *QuestionCard, toolName, raw string) {
	if toolName == "exit_plan_mode" {
		card.Plan = true
		if card.Ask == "" {
			card.Ask = "Approve the plan and switch to Execute mode?"
		}
		if len(card.Options) == 0 {
			card.Options = []QuestionOption{
				{Label: "Approve and execute"},
				{Label: "Keep planning"},
			}
		}
		return
	}
	parseQuestionArgs(card, raw)
}

func parseQuestionArgs(card *QuestionCard, raw string) {
	var body struct {
		Questions []struct {
			Question    string           `json:"question"`
			Options     []QuestionOption `json:"options"`
			MultiSelect bool             `json:"multi_select"`
		} `json:"questions"`
	}
	if json.Unmarshal([]byte(raw), &body) != nil || len(body.Questions) == 0 {
		return
	}
	card.Total = len(body.Questions)
	idx := card.Index
	if idx < 0 || idx >= len(body.Questions) {
		idx = 0
	}
	q := body.Questions[idx]
	if card.Ask == "" {
		card.Ask = q.Question
	}
	if len(card.Options) == 0 {
		card.Options = q.Options
	}
	if !card.Multi {
		card.Multi = q.MultiSelect
	}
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
		m.RunningProcs++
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
				if m.Items[i].Running && m.RunningProcs > 0 {
					m.RunningProcs--
				}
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

// lastUserSeq returns the stored sequence number of the last user message.
func (m *Model) lastUserSeq() int64 {
	for i := len(m.Items) - 1; i >= 0; i-- {
		if m.Items[i].Kind == itemUser && m.Items[i].Seq > 0 {
			return m.Items[i].Seq
		}
	}
	return 0
}

func silentDecision(d string) bool {
	return d == "auto" || d == "full"
}

func boolMeta(meta map[string]any, key string) bool {
	if meta == nil {
		return false
	}
	v, _ := meta[key].(bool)
	return v
}

func turnFooterFromMeta(meta map[string]any, at time.Time, fallbackMode, fallbackModel string) *TurnFooter {
	if meta == nil {
		return nil
	}
	ms := int64(floatMeta(meta, "ms"))
	rate := floatMeta(meta, "tok_per_s")
	model := stringMeta(meta, "model")
	if ms == 0 && rate == 0 && model == "" && countMeta(meta, "requests") == 0 {
		return nil
	}
	if model == "" {
		model = fallbackModel
	}
	return &TurnFooter{
		Mode:    nonEmpty(fallbackMode, "execute"),
		Model:   model,
		Ms:      ms,
		TokPerS: rate,
		At:      at,
	}
}

func floatMeta(meta map[string]any, key string) float64 {
	if meta == nil {
		return 0
	}
	v, _ := meta[key].(float64)
	return v
}

func stringMeta(meta map[string]any, key string) string {
	if meta == nil {
		return ""
	}
	v, _ := meta[key].(string)
	return v
}

func countMeta(meta map[string]any, key string) int {
	if meta == nil {
		return 0
	}
	v, _ := meta[key].(float64)
	return int(v)
}
