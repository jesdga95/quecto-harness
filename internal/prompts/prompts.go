// Package prompts holds every string sent to a model as markdown, embedded by
// name so a missing file fails the build rather than a turn. JSON schemas stay
// in Go, since they are structure rather than prose.
package prompts

import (
	"embed"
	"strings"
	"text/template"
)

//go:embed system.md system_execute.md mode_plan.md mode_execute.md date_change.md plan.md plan_approved.md plan_carried.md tool_write_plan.md tool_exit_plan_mode.md tool_read.md tool_read_image.md tool_grep.md tool_web_search.md tool_write.md tool_edit.md tool_bash.md tool_processes.md bash_moved.md bash_started.md reread.md tool_remember.md tool_schedule.md tool_todo_write.md tool_ask_user_question.md tool_subagent.md tool_send_message.md message.md compact.md compaction.md title.md attachment.md not_sent.md denial.md budget_spent.md repeat.md todo_note.md not_run.md outcome_unknown.md plan_continue.md subagent_result.md commit_message.md
var files embed.FS

// hasTool is the has the prompt templates take: whether the tools a turn sends
// include one the template is about to name. A tool the turn does not send is
// not named, or the model reaches for it and reads a denial.
var hasTool = template.FuncMap{"has": func(tool string, list []string) bool {
	for _, n := range list {
		if n == tool {
			return true
		}
	}
	return false
}}

var (
	systemTmpl     = template.Must(template.New("system").Funcs(hasTool).Parse(mustRead("system.md")))
	bodyTmpl       = template.Must(template.New("execute").Funcs(hasTool).Parse(mustRead("system_execute.md")))
	modePlanTmpl   = template.Must(template.New("mode_plan").Parse(mustRead("mode_plan.md")))
	dateChangeTmpl = template.Must(template.New("date_change").Parse(mustRead("date_change.md")))
	carriedTmpl    = template.Must(template.New("carried").Parse(mustRead("plan_carried.md")))
	planTmpl       = template.Must(template.New("plan").Parse(mustRead("plan.md")))
	approvedTmpl   = template.Must(template.New("approved").Parse(mustRead("plan_approved.md")))
	compactionTmpl = template.Must(template.New("compaction").Parse(mustRead("compaction.md")))
	attachmentTmpl = template.Must(template.New("attachment").Parse(mustRead("attachment.md")))
	notSentTmpl    = template.Must(template.New("not_sent").Parse(mustRead("not_sent.md")))
	titleTmpl      = template.Must(template.New("title").Parse(mustRead("title.md")))
	commitTmpl     = template.Must(template.New("commit").Parse(mustRead("commit_message.md")))
	messageTmpl    = template.Must(template.New("message").Parse(mustRead("message.md")))
	compactTmpl    = template.Must(template.New("compact").Parse(mustRead("compact.md")))
	continueTmpl   = template.Must(template.New("continue").Parse(mustRead("plan_continue.md")))
	resultTmpl     = template.Must(template.New("result").Parse(mustRead("subagent_result.md")))
	denialTmpl     = template.Must(template.New("denial").Parse(mustRead("denial.md")))
	repeatTmpl     = template.Must(template.New("repeat").Parse(mustRead("repeat.md")))
	noteTmpl       = template.Must(template.New("note").Parse(mustRead("todo_note.md")))
	movedTmpl      = template.Must(template.New("moved").Parse(mustRead("bash_moved.md")))
	startedTmpl    = template.Must(template.New("started").Parse(mustRead("bash_started.md")))
	rereadTmpl     = template.Must(template.New("reread").Parse(mustRead("reread.md")))
)

func mustRead(name string) string {
	b, err := files.ReadFile(name)
	if err != nil {
		panic("prompts: " + name + " is not embedded: add it to the go:embed list")
	}
	return strings.TrimRight(string(b), " \t\r\n")
}

// AgentBrief is one agent as the prompt names it to another: what it is called
// and what it is for. The model behind it is not named, since which model an
// agent runs is not what the one delegating chooses on.
type AgentBrief struct {
	Name string
	// Role is the one line saying what the agent is for.
	Role string
	// Slots is how many runs one reply may start on that agent at once: its
	// limit less the slot this turn holds when the agent is the one it runs
	// on. Read from stored config, so the line is the same tokens each turn.
	Slots int
}

// SystemVars are the values system.md takes. Rules are the project's, and
// Instructions is the agent's own text, which follow the built-in prompt in
// the same message. Every string here is inserted as a value and never
// parsed, so a template action inside one is text.
type SystemVars struct {
	Project string
	OS      string
	// Date is the calendar day the session runs on, YYYY-MM-DD in the host's
	// zone. It is the one value the clock moves, and at the day's granularity
	// it moves at most once a day: a running conversation keeps the same first
	// tokens for a whole day, so the prefill cache of it survives. Anything
	// finer would put a new token at the front of every request and re-prefill
	// the whole conversation each turn, so the time of day is left to
	// bash. Empty leaves the line out, which is the prompt the harness
	// sent before the date was possible.
	Date string
	// CanAsk, CanMessage and CanSearch say whether ask_user_question, send_message
	// and web_search are in this turn's request. The prompt names the tools
	// that were sent, or the model reaches for one it does not have.
	CanAsk     bool
	CanMessage bool
	CanSearch  bool
	// Agents are the ones this session may hand work to. Launcher is the handle
	// of the session that gave this one its task, empty when a person did.
	Agents []AgentBrief
	// SubagentWait is what a subagent call does when it does not say: wait, or
	// start the agent in the background.
	SubagentWait bool
	Launcher     string
	Instructions string
	// Memory is the notes the session holds.
	Memory []string
	// GlobalRules is the state directory's AGENTS.md, loaded for every project
	// ahead of the project's own rules.
	GlobalRules     string
	GlobalRulesPath string
	// Rules is the project's rules file as the harness read it this turn, and
	// RulesName the file's name as it stands on disk, which the label names.
	// Empty Rules omits the section, which is the prompt before the file was
	// possible.
	Rules     string
	RulesName string
	// Tools names the tools this turn's request carries, in the order sent.
	Tools []string
	// NotAllTools says the list above is short of every tool the harness
	// knows, so the rules or the history may name one the model cannot reach.
	NotAllTools bool
	// MCPServers names the MCP servers whose tools this turn carries. Empty
	// leaves the prompt as it is without MCP.
	MCPServers []string
}

// DateChange renders the one-line note placed in front of the first user
// message sent on a new calendar day, so the head of the system prompt stays
// pinned and preserves the model server's KV prefix cache across midnight.
func DateChange(date string) string {
	var b strings.Builder
	if err := dateChangeTmpl.Execute(&b, struct{ Date string }{date}); err != nil {
		panic("prompts: render date_change.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

// System renders the shared head around the body. It is the same in every
// mode, so a mode switch leaves the head of the prompt as it was; plan mode's
// rules arrive in the message sent in it. The body is rendered first and
// inserted as a value. Rules are trimmed, so a file of whitespace alone leaves
// the prompt the one sent without it.
func System(v SystemVars) string {
	v.GlobalRules = strings.TrimSpace(v.GlobalRules)
	v.Rules = strings.TrimSpace(v.Rules)
	var bb strings.Builder
	if err := bodyTmpl.Execute(&bb, v); err != nil {
		panic("prompts: render the execute body: " + err.Error())
	}
	head := struct {
		SystemVars
		ToolsLine string
		MCPLine   string
		Body      string
	}{v, strings.Join(v.Tools, ", "), strings.Join(v.MCPServers, ", "), strings.TrimRight(bb.String(), " \t\r\n")}
	var b strings.Builder
	if err := systemTmpl.Execute(&b, head); err != nil {
		panic("prompts: render system.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

// PlanVars is a plan as the model is shown it.
type PlanVars struct {
	Title      string
	Goal       string
	Code       []string
	Tests      []string
	Validation []string
	Migration  string
	Risks      []string
	Steps      []string
	Execution  []string
	Open       []string
	Preview    string
}

// Plan renders an approved plan for the execute prompt.
func Plan(v PlanVars) string {
	var b strings.Builder
	if err := planTmpl.Execute(&b, v); err != nil {
		panic("prompts: render plan.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

// PlanContinue is the message that sends a turn back to an approved plan it
// stopped short of, naming how much is left and the step to take next.
func PlanContinue(left, total int, next string) string {
	var b strings.Builder
	v := struct {
		Left, Total int
		Next        string
	}{left, total, next}
	if err := continueTmpl.Execute(&b, v); err != nil {
		panic("prompts: render plan_continue.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

// PlanApproved is the message that starts the turn carrying out a plan. It
// carries the plan as Plan renders it, so the plan is in the history from the
// point it was approved.
func PlanApproved(title, plan string, execution bool) string {
	var b strings.Builder
	if err := approvedTmpl.Execute(&b, struct {
		Title, Plan string
		Execution   bool
	}{title, plan, execution}); err != nil {
		panic("prompts: render plan_approved.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

// PlanCarried is an approved plan carried past past the compaction that summarised
// the message it was approved in.
func PlanCarried(plan string) string {
	var b strings.Builder
	if err := carriedTmpl.Execute(&b, struct{ Plan string }{plan}); err != nil {
		panic("prompts: render plan_carried.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

// ModePlan is plan mode's rules, carried in the first message sent in it.
// canAsk says the session answers to a person, so it writes a plan;
// question and canSearch say whether ask_user_question and web_search are sent. slots is how many agents the
// plan may use at once, the planner being agent 0.
func ModePlan(canAsk, question, canSearch bool, slots int) string {
	var b strings.Builder
	v := struct {
		CanAsk, Question, CanSearch bool
		Slots, Last                 int
	}{canAsk, question, canSearch, slots, slots - 1}
	if err := modePlanTmpl.Execute(&b, v); err != nil {
		panic("prompts: render mode_plan.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

// ModeExecute is the line carried in the first message sent after plan mode
// was left without an approval.
func ModeExecute() string { return mustRead("mode_execute.md") }

// Compact asks for the summary a compaction keeps. kept says the latest
// messages stay as they are, so the summary covers what came before them.
func Compact(kept bool) string {
	var b strings.Builder
	if err := compactTmpl.Execute(&b, struct{ Kept bool }{kept}); err != nil {
		panic("prompts: render compact.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

// CompactionVars fills the message a summary is sent back as. Carry is what
// the summarised messages held that the work still needs: plan mode's rules,
// or the approved plan. Kept says messages follow the summary word for word.
type CompactionVars struct {
	Summary, Todos, Carry, LastUser string
	Kept                            bool
}

// Compaction is the message the summary is sent back as, so the entry keeps
// the summary alone and the framing lives here with the other prompts.
func Compaction(v CompactionVars) string {
	var b strings.Builder
	if err := compactionTmpl.Execute(&b, v); err != nil {
		panic("prompts: render compaction.md: " + err.Error())
	}
	return b.String()
}

// Message is one agent's message to another, as the model is shown it. A
// message from a person carries no such line, so this is what says which of
// the two a turn is answering.
func Message(from, session, text string) string {
	var b strings.Builder
	v := struct{ From, Session, Text string }{from, session, text}
	if err := messageTmpl.Execute(&b, v); err != nil {
		panic("prompts: render message.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

// Denial is what the model is told about a call the user refused, with the
// reason they gave, if any.
func Denial(reason string) string {
	var b strings.Builder
	if err := denialTmpl.Execute(&b, struct{ Reason string }{strings.TrimSpace(reason)}); err != nil {
		panic("prompts: render denial.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

// TodoNote is the line a tool result carries while the plan has steps left,
// naming next, the step in hand.
func TodoNote(next string) string {
	var b strings.Builder
	v := struct{ Next string }{next}
	if err := noteTmpl.Execute(&b, v); err != nil {
		panic("prompts: render todo_note.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

// Repeat is the note added to the result of a call the model has made count
// times in a row unchanged. firm adds the line for a model that keeps on.
func Repeat(tool string, count int, firm bool) string {
	var b strings.Builder
	v := struct {
		Tool  string
		Count int
		Firm  bool
	}{tool, count, firm}
	if err := repeatTmpl.Execute(&b, v); err != nil {
		panic("prompts: render repeat.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

// Reread is the note added to a read of a file the model has read count times
// in a row, whatever the ranges.
func Reread(path string, count int) string {
	var b strings.Builder
	v := struct {
		Path  string
		Count int
	}{path, count}
	if err := rereadTmpl.Execute(&b, v); err != nil {
		panic("prompts: render reread.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

// SubagentResult is what a subagent call waited for, as its tool result.
func SubagentResult(agent, text string) string {
	var b strings.Builder
	if err := resultTmpl.Execute(&b, struct{ Agent, Text string }{agent, text}); err != nil {
		panic("prompts: render subagent_result.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

// Attachment is one file the user attached, as the model is shown it.
func Attachment(path, content string) string {
	var b strings.Builder
	if err := attachmentTmpl.Execute(&b, struct{ Path, Content string }{path, content}); err != nil {
		panic("prompts: render attachment.md: " + err.Error())
	}
	return b.String()
}

// NotSent stands in for an attached file the model server was not sent, and
// says why.
func NotSent(name, reason string) string {
	var b strings.Builder
	if err := notSentTmpl.Execute(&b, struct{ Name, Reason string }{name, reason}); err != nil {
		panic("prompts: render not_sent.md: " + err.Error())
	}
	return b.String()
}

func ToolRead() string            { return mustRead("tool_read.md") }
func ToolReadImage() string       { return mustRead("tool_read_image.md") }
func ToolGrep() string            { return mustRead("tool_grep.md") }
func ToolWebSearch() string       { return mustRead("tool_web_search.md") }
func ToolWrite() string           { return mustRead("tool_write.md") }
func ToolEdit() string            { return mustRead("tool_edit.md") }
func ToolBash() string            { return mustRead("tool_bash.md") }
func ToolProcesses() string       { return mustRead("tool_processes.md") }
func ToolRemember() string        { return mustRead("tool_remember.md") }
func ToolSchedule() string        { return mustRead("tool_schedule.md") }
func ToolTodoWrite() string       { return mustRead("tool_todo_write.md") }
func ToolAskUserQuestion() string { return mustRead("tool_ask_user_question.md") }
func ToolSubagent() string        { return mustRead("tool_subagent.md") }
func ToolSendMessage() string     { return mustRead("tool_send_message.md") }
func ToolExitPlanMode() string    { return mustRead("tool_exit_plan_mode.md") }
func ToolWritePlan() string       { return mustRead("tool_write_plan.md") }
func BudgetSpent() string         { return mustRead("budget_spent.md") }
func NotRun() string              { return mustRead("not_run.md") }

// BashMoved is the result of a bash call whose command moved to the
// background before it ended. Why opens the sentence; Output is what it has
// printed so far, which may be empty.
func BashMoved(why, id string, pid int, output string) string {
	var b strings.Builder
	v := struct {
		Why, ID, Output string
		PID             int
	}{why, id, output, pid}
	if err := movedTmpl.Execute(&b, v); err != nil {
		panic("prompts: render bash_moved.md: " + err.Error())
	}
	return b.String()
}

// BashStarted is the result of a bash call started in the background. Spill is
// the file holding its whole output, empty when there is none.
func BashStarted(id string, pid int, spill string) string {
	var b strings.Builder
	v := struct {
		ID, Spill string
		PID       int
	}{id, spill, pid}
	if err := startedTmpl.Execute(&b, v); err != nil {
		panic("prompts: render bash_started.md: " + err.Error())
	}
	return strings.TrimRight(b.String(), " \t\r\n")
}

func OutcomeUnknown() string { return mustRead("outcome_unknown.md") }

// CommitMessage asks for a commit message for a diff. Recent is the newest
// subjects in the repository, and Cut says the diff was shortened to fit.
func CommitMessage(diff string, recent []string, cut bool) string {
	var b strings.Builder
	vars := struct {
		Diff   string
		Recent []string
		Cut    bool
	}{diff, recent, cut}
	if err := commitTmpl.Execute(&b, vars); err != nil {
		panic("prompts: render commit_message.md: " + err.Error())
	}
	return b.String()
}

// Title asks for a name for the task the opening message describes. It carries
// that message rather than following the conversation, so the request stands on
// its own and can be made before the conversation exists.
func Title(text string) string {
	var b strings.Builder
	if err := titleTmpl.Execute(&b, struct{ Text string }{text}); err != nil {
		panic("prompts: render title.md: " + err.Error())
	}
	return b.String()
}
