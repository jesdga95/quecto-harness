package agent

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"unicode/utf8"

	"github.com/jesdga95/quecto-harness/internal/config"
	"github.com/jesdga95/quecto-harness/internal/llm"
	"github.com/jesdga95/quecto-harness/internal/mcp"
	"github.com/jesdga95/quecto-harness/internal/prompts"
	"github.com/jesdga95/quecto-harness/internal/store"
	"github.com/jesdga95/quecto-harness/internal/tools"
)

// maxTitle bounds, in characters, the name a subagent run is filed under.
const maxTitle = 60

// rulesFile is the project's own rules. It is read once per turn and carried
// in the system prompt, which is what makes its cost a fixed part of every
// request rather than a file the model has to go find.
const rulesFile = "AGENTS.md"

// brief is what the prompt and the request need beyond the agent and the
// project: which tools were sent, who can take work, the handle of the
// session that gave this one its task, and the project's rules as this turn
// read them.
type brief struct {
	offer    tools.Offer
	agents   []prompts.AgentBrief
	launcher string
	// caller is the agent the turn runs on, as the offer read it.
	caller config.Agent
	// subagentWait is what a call that does not say whether it waits does.
	subagentWait bool
	// globalRules is the content of AGENTS.md in the harness state directory,
	// loaded for every project ahead of the project's own rules file.
	globalRules     string
	globalRulesPath string
	// rules is the content of the project's rules file and rulesName the
	// file's name as it stands on disk. Both empty is a project with none.
	rules     string
	rulesName string
}

// slots is how many agents a plan may use at once: the caller and every run it
// can start.
func (b brief) slots() int {
	n := 1
	for _, a := range b.agents {
		n += a.Slots
	}
	return n
}

// findRulesFile names the rules file in a project root, exact case first and
// then any casing of it, so a file a person named agents.md is read on a
// case-sensitive filesystem as well.
func findRulesFile(project string) (string, error) {
	entries, err := os.ReadDir(project)
	if err != nil {
		return "", err
	}
	var folded string
	for _, d := range entries {
		if !d.Type().IsRegular() {
			continue
		}
		if d.Name() == rulesFile {
			return d.Name(), nil
		}
		if folded == "" && strings.EqualFold(d.Name(), rulesFile) {
			folded = d.Name()
		}
	}
	return folded, nil
}

// readRules reads the project's rules file, in any casing. A file over the
// attachment cap is skipped whole with a note saying so, and a read error is
// the same: the turn runs without the rules rather than failing over them,
// and the model can still read the file itself.
func readRules(project string) (content, name, note string) {
	name, err := findRulesFile(project)
	if err != nil || name == "" {
		return "", "", ""
	}
	info, err := os.Stat(filepath.Join(project, name))
	if err != nil || info.Size() == 0 {
		return "", "", ""
	}
	if info.Size() > tools.MaxAttachment {
		return "", name, fmt.Sprintf("%s is %d kb, the limit is %d kb: it is not in the prompt",
			name, info.Size()/1024, tools.MaxAttachment/1024)
	}
	raw, err := os.ReadFile(filepath.Join(project, name))
	if err != nil {
		return "", name, fmt.Sprintf("%s could not be read: check the permissions on the file", name)
	}
	return string(raw), name, ""
}

// briefFor reads what a session may do this turn. A subagent hands work to
// nobody and asks nobody, so it is offered neither subagent nor ask_user_question;
// what it has instead is the launcher waiting on it. The rules file is read
// outside the lock, like the image bytes a message carries.
func (e *Engine) briefFor(ctx context.Context, s *Session, cfg config.Config) brief {
	s.mu.Lock()
	parent, mine, mode, project, set, custom := s.Parent, s.AgentID, s.Mode, s.Project, s.Toolset, s.Tools
	routine := s.RoutineMode != ""
	s.mu.Unlock()
	var globalRules, globalRulesPath, globalNote string
	if home := e.cfg.Paths().Home; home != "" && filepath.Clean(home) != filepath.Clean(project) {
		var globalName string
		globalRules, globalName, globalNote = readRules(home)
		if globalName != "" {
			globalRulesPath = filepath.Join(home, globalName)
		}
	}
	rules, rulesName, note := readRules(project)
	if globalNote != "" && note != "" {
		note = globalNote + "\n" + note
	} else if globalNote != "" {
		note = globalNote
	}
	e.showRulesNote(s, note)
	b := brief{
		globalRules:     globalRules,
		globalRulesPath: globalRulesPath,
		rules:           rules,
		rulesName:       rulesName,
		subagentWait:    cfg.SubagentWait,
	}
	if parent != "" {
		// A subagent hands work to nobody and asks nobody, but it still
		// searches: research delegated down is what web_search is for.
		b.offer = tools.Offer{Set: set, Custom: custom, Mode: mode, Message: true, Search: cfg.Search.Enabled()}
		b.offer.MCP = e.mcpTools(ctx, s, project, set)
		b.launcher = parent
		return b
	}
	// A routine's own run does not schedule more.
	b.offer = tools.Offer{Set: set, Custom: custom, Mode: mode, Ask: true, Message: true, Search: cfg.Search.Enabled(), Schedule: !routine}
	b.offer.MCP = e.mcpTools(ctx, s, project, set)
	me, _ := cfg.AgentByID(mine)
	b.caller = me
	// What is named is what the caller may hand work to, so a list that names
	// nothing offers the tool at all, the way a roster with no enabled agents
	// did.
	b.agents = handOff(cfg, me)
	b.offer.Agents = len(b.agents) > 0
	return b
}

// handOff lists the agents the caller may hand work to and how many runs each
// takes at once. The count is the agent's limit less the slot the caller holds
// when the agent is the one it runs on, read from stored config so the head of
// the prompt is the same tokens each turn. An agent with no room left is not
// listed at all.
func handOff(cfg config.Config, me config.Agent) []prompts.AgentBrief {
	var out []prompts.AgentBrief
	for _, a := range cfg.Agents {
		if !a.Enabled || !slices.Contains(me.Calls, a.ID) {
			continue
		}
		free := a.Concurrency
		if a.ID == me.ID {
			free--
		}
		if free < 1 {
			continue
		}
		out = append(out, prompts.AgentBrief{Name: a.Name, Role: role(a), Slots: free})
	}
	return out
}

// planSlots is how many agents a plan may use at once: the one that plans, and
// every run it can start. A plan with one slot gives every file to agent 0.
func (e *Engine) planSlots(s *Session) int {
	s.mu.Lock()
	mine := s.AgentID
	s.mu.Unlock()
	cfg := e.cfg.Config()
	me, _ := cfg.AgentByID(mine)
	n := 1
	for _, a := range handOff(cfg, me) {
		n += a.Slots
	}
	return n
}

// mcpTools reads what the MCP servers offer a turn in project. A server left
// out is said once in the transcript, the way a rules file that cannot be read
// is, and said again only when the reason changes.
func (e *Engine) mcpTools(ctx context.Context, s *Session, project string, set config.Toolset) []mcp.Offered {
	if e.mcp == nil || !tools.InSet(set, nil, mcp.WirePrefix) {
		return nil
	}
	offered, notes := e.mcp.Tools(ctx, project)
	note := strings.Join(notes, "\n")
	s.mu.Lock()
	if note == s.mcpNote {
		s.mu.Unlock()
		return offered
	}
	s.mcpNote = note
	var entry store.Entry
	if note != "" {
		entry = s.appendEntry(store.Entry{Kind: "status", Content: note, InContext: false, Visible: true})
	}
	s.mu.Unlock()
	if note != "" {
		e.save(s)
		e.publish(s.ID, ev("status_entry", map[string]any{"content": entry.Content}))
	}
	return offered
}

// showRulesNote records that the project's rules are not in the prompt, so
// the transcript says why. A note already shown is not repeated, and a file
// that fits again warns nothing.
func (e *Engine) showRulesNote(s *Session, note string) {
	s.mu.Lock()
	if note == s.rulesNote {
		s.mu.Unlock()
		return
	}
	s.rulesNote = note
	var entry store.Entry
	if note != "" {
		entry = s.appendEntry(store.Entry{Kind: "status", Content: note, InContext: false, Visible: true})
	}
	s.mu.Unlock()
	if note == "" {
		return
	}
	e.save(s)
	e.publish(s.ID, ev("status_entry", map[string]any{"content": entry.Content}))
}

// role is what the delegation list says an agent is for: its description, or
// the first line of its instructions when it has none, which is where the
// answer was read from before the field existed.
func role(a config.Agent) string {
	text := a.Description
	if text == "" {
		text = a.Instructions
	}
	line, _, _ := strings.Cut(strings.TrimSpace(text), "\n")
	return strings.TrimSpace(line)
}

// rootOf is the conversation a session belongs to, which is where its
// permission cards are drawn.
func (e *Engine) rootOf(s *Session) string {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.Parent != "" {
		return s.Parent
	}
	return s.ID
}

// busy counts the sessions running one agent that have a turn under way,
// whoever started them. A model pinned to one slot answers one request at a
// time, so a conversation and a subagent on the same agent are one queue.
// childrenRunning reports whether a subagent this session launched is still
// working.
func (e *Engine) childrenRunning(parent string) bool {
	for _, c := range e.liveSessions() {
		c.mu.Lock()
		running := c.Parent == parent && c.state != StateIdle
		c.mu.Unlock()
		if running {
			return true
		}
	}
	return false
}

func (e *Engine) busy(agentID string) int {
	n := 0
	for _, s := range e.liveSessions() {
		s.mu.Lock()
		mine, state := s.AgentID, s.state
		s.mu.Unlock()
		if mine == agentID && state != StateIdle {
			n++
		}
	}
	return n
}

// liveChildren are the subagent runs of one session that are still working. A
// child that is not working is idle in the store and costs nothing.
func (e *Engine) liveChildren(parentID string) []*Session {
	var out []*Session
	for _, s := range e.liveSessions() {
		if s.Parent == parentID && s.State() != StateIdle {
			out = append(out, s)
		}
	}
	return out
}

// launch is a subagent started for a call that waits for its result. done
// receives the result when the subagent's turn ends.
type launch struct {
	child *Session
	agent string
	err   error
	done  chan string
}

// waits reports whether a subagent call waits for its result. A call that says
// is taken at its word, and one that does not follows the setting.
func waits(call llm.ToolCall, byDefault bool) bool {
	var args struct {
		Wait *bool `json:"wait"`
	}
	if json.Unmarshal([]byte(call.Function.Arguments), &args) != nil || args.Wait == nil {
		return byDefault
	}
	return *args.Wait
}

// runAgent runs a subagent call. One that waits blocks until the subagent's
// turn ends and answers with its result; one that does not answers with the
// handle, and the result arrives later as a message.
func (e *Engine) runAgent(ctx context.Context, s *Session, call llm.ToolCall) (tools.Result, error) {
	if l := s.takeLaunch(call.ID); l != nil {
		return e.awaitAgent(ctx, call, l)
	}
	if waits(call, e.cfg.Config().SubagentWait) {
		return e.awaitAgent(ctx, call, e.launch(s, call))
	}
	child, target, err := e.startAgent(s, call, nil)
	if err != nil {
		return tools.Result{}, err
	}
	// The handle is on the entry as well as in the sentence, so a page loaded
	// later still links the row to the transcript it started. The live count
	// goes at the tail of the conversation, never in the prompt that opens it.
	out := fmt.Sprintf("started %s (%s)", target.Name, child.ID)
	if limit := target.Concurrency; limit > 0 {
		out = fmt.Sprintf("%s; %d of its %d slots in use", out, e.busy(target.ID), limit)
	}
	out += ". Do not wait for it: you will be told when it finishes and its result arrives as a message"
	return tools.Result{
		Output: out,
		Meta:   map[string]any{"session": child.ID, "agent": target.Name, "background": true},
	}, nil
}

// full says an agent has no slot left for another run.
func full(a config.Agent) error {
	return fmt.Errorf("subagent: %s runs up to %d at a time and that many are working now: wait for one to finish, or pick another agent",
		a.Name, a.Concurrency)
}

// refuse answers a subagent call this turn did not send, from the agent and
// config that built the offer, so a change since takes effect from the next
// turn. A call the turn did send returns nil and goes on to the tool.
func (b brief) refuse(turn config.Config, call llm.ToolCall) error {
	if call.Function.Name != "subagent" || b.offer.Agents {
		return nil
	}
	if b.launcher != "" {
		return errors.New("subagent: a subagent hands work to nobody: do the task yourself")
	}
	var args struct {
		Agent string `json:"agent"`
	}
	json.Unmarshal([]byte(call.Function.Arguments), &args)
	target, err := findAgent(turn, b.caller, args.Agent)
	if err != nil {
		return err
	}
	// handOff left out an agent it found only when it had no slot left.
	return full(target)
}

// prelaunch starts every waiting subagent call in the run that begins at i,
// so calls made together in one reply work at the same time. Each call then
// waits on its own launch when the loop reaches it.
func (e *Engine) prelaunch(s *Session, calls []llm.ToolCall, i int) {
	byDefault := e.cfg.Config().SubagentWait
	j := i
	for j < len(calls) && calls[j].Function.Name == "subagent" && waits(calls[j], byDefault) {
		j++
	}
	if j-i < 2 {
		return
	}
	for _, call := range calls[i:j] {
		s.mu.Lock()
		_, held := s.launches[call.ID]
		s.mu.Unlock()
		if held {
			continue
		}
		l := e.launch(s, call)
		s.mu.Lock()
		if s.launches == nil {
			s.launches = map[string]*launch{}
		}
		s.launches[call.ID] = l
		s.mu.Unlock()
	}
}

// launch starts a subagent whose result is handed back rather than sent as a
// message.
func (e *Engine) launch(s *Session, call llm.ToolCall) *launch {
	done := make(chan string, 1)
	child, target, err := e.startAgent(s, call, done)
	return &launch{child: child, agent: target.Name, err: err, done: done}
}

// awaitAgent blocks until a launched subagent's turn ends, or this turn is
// stopped, which stops the subagent with it.
func (e *Engine) awaitAgent(ctx context.Context, call llm.ToolCall, l *launch) (tools.Result, error) {
	if l.err != nil {
		return tools.Result{}, l.err
	}
	meta := map[string]any{"session": l.child.ID, "agent": l.agent}
	select {
	case text := <-l.done:
		return tools.Result{Output: prompts.SubagentResult(l.agent, text), Meta: meta}, nil
	case <-ctx.Done():
		return tools.Result{Output: fmt.Sprintf("stopped before %s finished", l.agent), Meta: meta}, nil
	}
}

// startAgent checks a subagent call and starts the subagent on the named
// agent. A waiter set here receives the result of its first turn instead of
// the launcher getting it as a message; it is set before the turn starts, so
// a turn that ends at once still finds it.
func (e *Engine) startAgent(s *Session, call llm.ToolCall, waiter chan string) (*Session, config.Agent, error) {
	var args struct {
		Agent string `json:"agent"`
		Title string `json:"title"`
		Task  string `json:"task"`
		// Wait is decoded here so a value that is not a boolean fails the call.
		Wait *bool `json:"wait"`
	}
	if err := tools.DecodeArgs("subagent", json.RawMessage(call.Function.Arguments), &args); err != nil {
		return nil, config.Agent{}, err
	}
	title := strings.Join(strings.Fields(args.Title), " ")
	if title == "" {
		return nil, config.Agent{}, errors.New("subagent: title is empty, name the task in a few words")
	}
	if n := utf8.RuneCountInString(title); n > maxTitle {
		return nil, config.Agent{}, fmt.Errorf("subagent: title is %d characters, the most is %d", n, maxTitle)
	}
	task := strings.TrimSpace(args.Task)
	if task == "" {
		return nil, config.Agent{}, errors.New("subagent: task is empty, say what the agent is to do")
	}

	cfg := e.cfg.Config()
	s.mu.Lock()
	mine, project, mode := s.AgentID, s.Project, s.Mode
	s.mu.Unlock()
	me, _ := cfg.AgentByID(mine)

	target, err := findAgent(cfg, me, args.Agent)
	if err != nil {
		return nil, config.Agent{}, err
	}
	if err := usable(target); err != nil {
		return nil, config.Agent{}, fmt.Errorf("subagent: %s is not ready: %s", target.Name, err)
	}
	// The limit belongs to the agent being asked, not to the one asking: what
	// it counts is requests to one model server. This session is one of them,
	// so an agent that runs one at a time cannot take work from itself.
	if live := e.busy(target.ID); target.Concurrency > 0 && live >= target.Concurrency {
		return nil, config.Agent{}, full(target)
	}

	// A subagent keeps its launcher's toolset, so it is never sent a tool the
	// launcher was not.
	child := newSession(store.NewID(), project, target.ID, target.Model, s.Toolset)
	child.Parent, child.Tools = s.ID, s.Tools
	// A subagent works in the mode of the session that launched it, so a
	// planner's researcher changes no files either.
	child.Mode = mode
	s.mu.Lock()
	child.RoutineMode = s.RoutineMode
	s.mu.Unlock()
	child.Title = title
	child.Named = true
	child.waiter = waiter
	e.mu.Lock()
	e.live[child.ID] = child
	e.mu.Unlock()
	e.save(child)

	if _, err := e.deliverFrom(child, sender{Name: me.Name, Session: s.ID}, task, nil); err != nil {
		return nil, config.Agent{}, fmt.Errorf("subagent: %s", err)
	}
	e.publish(s.ID, ev("child", map[string]any{
		"call_id": call.ID, "session": child.ID, "agent": target.Name,
		"title": child.Title, "state": string(StatePreflight)}))
	return child, target, nil
}

// sendMessage delivers one agent's message to the other end of a launch. It is
// the same path a typed message takes, so it joins a turn that is running and
// starts one that is not.
func (e *Engine) sendMessage(s *Session, call llm.ToolCall) (tools.Result, error) {
	var args struct {
		To   string `json:"to"`
		Text string `json:"text"`
	}
	if err := tools.DecodeArgs("send_message", json.RawMessage(call.Function.Arguments), &args); err != nil {
		return tools.Result{}, err
	}
	text := strings.TrimSpace(args.Text)
	if text == "" {
		return tools.Result{}, errors.New("send_message: text is empty")
	}

	to := strings.TrimSpace(args.To)
	s.mu.Lock()
	parent, mine := s.Parent, s.AgentID
	s.mu.Unlock()
	if strings.EqualFold(to, "parent") {
		to = parent
	}
	if to == "" {
		return tools.Result{}, errors.New("send_message: nobody gave you this task, so there is no parent to answer")
	}

	target, err := e.Get(to)
	if err != nil {
		return tools.Result{}, e.unreachable(s, args.To)
	}
	target.mu.Lock()
	reachable := target.ID == parent || target.Parent == s.ID
	target.mu.Unlock()
	if !reachable {
		return tools.Result{}, e.unreachable(s, args.To)
	}

	me, _ := e.cfg.Config().AgentByID(mine)
	sent, err := e.deliverFrom(target, sender{Name: me.Name, Session: s.ID}, text, nil)
	if err != nil {
		return tools.Result{}, fmt.Errorf("send_message: %s", err)
	}
	// A sender with nothing left to do has no way to wait for the answer, so
	// the result says what ends the wait rather than leaving it to work it out.
	if sent.Queued {
		return tools.Result{Output: "sent, and it joins the turn already running. a reply starts a new turn, so end this one unless you have work left"}, nil
	}
	return tools.Result{Output: "sent. a reply starts a new turn, so end this one unless you have work left"}, nil
}

// unreachable answers a send_message addressed to something this session
// cannot reach, naming the handles that would have worked.
func (e *Engine) unreachable(s *Session, to string) error {
	s.mu.Lock()
	parent := s.Parent
	s.mu.Unlock()
	var handles []string
	if parent != "" {
		handles = append(handles, parent)
	}
	for _, c := range e.liveSessions() {
		if c.Parent == s.ID {
			handles = append(handles, c.ID)
		}
	}
	if len(handles) == 0 {
		return fmt.Errorf("send_message: %q is not a handle you can reach: you have launched nobody", to)
	}
	return fmt.Errorf("send_message: %q is not a handle you can reach: send to %s",
		to, strings.Join(handles, " or "))
}

// report rolls the files a subagent wrote onto its launcher and hands over
// what the turn finished with, which is the subagent's result. send_message
// carries a question or progress mid-task and does not stand in for that, so
// a turn that used it reports its answer too.
func (e *Engine) report(child *Session) {
	child.mu.Lock()
	parentID, agentID, title := child.Parent, child.AgentID, child.Title
	child.mu.Unlock()
	parent, err := e.Get(parentID)
	if err != nil {
		return
	}
	e.announceWrites(parent)

	from, _ := e.cfg.Config().AgentByID(agentID)
	limit := e.cfg.Config().OutputLimitBytes
	if limit <= 0 {
		limit = 16384
	}
	text, _ := tools.Truncate(e.answerOf(child), limit)
	// A launcher waiting on the call takes the result as its tool result, and
	// a message on top of it would say the same thing twice.
	child.mu.Lock()
	waiter := child.waiter
	child.waiter = nil
	child.mu.Unlock()
	if waiter != nil {
		waiter <- text
		return
	}
	meta := reportMeta(child.ID, from.Name, title, text)
	if _, err := e.deliverFromMeta(parent, sender{Name: from.Name, Session: child.ID}, text, nil, meta); err != nil {
		e.publish(parent.ID, ev("error", map[string]any{"kind": "internal", "message": err.Error()}))
	}
}

// reportMeta records a background subagent's answer on the message that
// carries it, for the transcript to draw as a row. It is a list so that
// answers queued together keep a record each.
func reportMeta(session, agent, title, text string) map[string]any {
	rec := map[string]any{"session": session, "agent": agent, "title": title, "text": text}
	return map[string]any{"reports": []any{rec}}
}

// answerOf is what a subagent finished with: its last reply, or the sentence
// saying why there is none.
func (e *Engine) answerOf(child *Session) string {
	child.mu.Lock()
	defer child.mu.Unlock()
	answer, cut, last := "", false, true
	for i := len(child.Entries) - 1; i >= 0; i-- {
		if child.Entries[i].Kind != "assistant" {
			continue
		}
		// The last reply is the one that says whether the model ran out of
		// room, whichever reply the answer is taken from.
		if last {
			reason, _ := child.Entries[i].Meta["finish_reason"].(string)
			cut, last = llm.CutOff(reason), false
		}
		if strings.TrimSpace(child.Entries[i].Content) != "" {
			answer = child.Entries[i].Content
			break
		}
	}
	switch {
	case cut:
		return joinMessages(answer, "The task ran out of room: its last reply was cut off at the token limit.")
	case child.state == StateStopped:
		return joinMessages(answer, "The task was stopped before it finished.")
	case child.state == StateFailed:
		return joinMessages(answer, "The task failed and did not finish.")
	case answer == "":
		return "The task ended with nothing to report."
	}
	return answer
}

// announceWrites tells a launcher that a subagent has finished, since its own
// stream carries no tool output for the files the subagent wrote and the
// working tree it shows may have moved.
func (e *Engine) announceWrites(parent *Session) {
	e.publish(parent.ID, ev("changed", nil))
}

// findAgent matches an agent by name, which is what the model was given. It
// may match only what the caller was told: an enabled agent on the caller's
// list. A disabled one and one off the list are refused by name and left out
// of the names a misspelled call is told.
func findAgent(cfg config.Config, me config.Agent, name string) (config.Agent, error) {
	want := strings.TrimSpace(name)
	var names []string
	for _, a := range cfg.Agents {
		if !a.Enabled || !slices.Contains(me.Calls, a.ID) {
			continue
		}
		if strings.EqualFold(a.Name, want) {
			return a, nil
		}
		names = append(names, a.Name)
	}
	if len(names) == 0 {
		return config.Agent{}, errors.New("subagent: there are no agents to run this")
	}
	if want == "" {
		return config.Agent{}, fmt.Errorf("subagent: agent is empty: name one of %s", strings.Join(names, ", "))
	}
	return config.Agent{}, fmt.Errorf("subagent: no agent named %q. There is %s",
		want, strings.Join(names, ", "))
}
