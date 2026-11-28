package prompts

import (
	"strings"
	"testing"

	"github.com/jesdga95/quecto-harness/internal/store"
)

func TestEveryFileIsEmbeddedAndNonEmpty(t *testing.T) {
	for name, get := range map[string]func() string{
		"tool_read.md":              ToolRead,
		"tool_read_image.md":        ToolReadImage,
		"tool_grep.md":              ToolGrep,
		"tool_web_search.md":        ToolWebSearch,
		"tool_write.md":             ToolWrite,
		"tool_edit.md":              ToolEdit,
		"tool_bash.md":              ToolBash,
		"tool_todo_write.md":        ToolTodoWrite,
		"tool_ask_user_question.md": ToolAskUserQuestion,
		"tool_subagent.md":          ToolSubagent,
		"tool_send_message.md":      ToolSendMessage,
		"compact.md":                func() string { return Compact(true) },
		"title.md":                  func() string { return Title("name this") },
		"bash_moved.md":             func() string { return BashMoved("Still running after 30s", "p-1", 7, "") },
		"todo_note.md":              func() string { return TodoNote("write the test") },
	} {
		if strings.TrimSpace(get()) == "" {
			t.Errorf("%s is empty", name)
		}
	}
}

// A command moved to the background is reported with what it printed, and
// the model is told not to wait for it.
func TestBashMovedSaysNotToWait(t *testing.T) {
	got := BashMoved("Still running after 30s", "p-1", 7, "line one")
	for _, want := range []string{"Still running after 30s, so it was moved to the background as p-1 (pid 7).", "Do not sleep or poll", "Output so far:\nline one"} {
		if !strings.Contains(got, want) {
			t.Errorf("result %q does not say %q", got, want)
		}
	}
	if strings.Contains(BashMoved("x", "p-1", 7, ""), "Output so far") {
		t.Error("a command that printed nothing still names its output")
	}
}

func TestTitleCarriesTheMessage(t *testing.T) {
	got := Title("count the digits of pi")
	if !strings.Contains(got, "count the digits of pi") {
		t.Errorf("title prompt did not substitute: %q", got)
	}
	if strings.Contains(got, "{{") {
		t.Errorf("title prompt left a template action: %q", got)
	}
}

func TestSystemSubstitutesItsFields(t *testing.T) {
	got := System(SystemVars{Project: "/Users/user/src/x", OS: "darwin", Date: "2026-02-06", Tools: execTools})
	if !strings.Contains(got, "/Users/user/src/x") || !strings.Contains(got, "darwin") || !strings.Contains(got, "Today's date is 2026-02-06.") {
		t.Errorf("system prompt did not substitute: %q", got)
	}
	if strings.Contains(got, "{{") {
		t.Errorf("system prompt left a template action: %q", got)
	}
	for _, tool := range []string{"read", "write", "bash"} {
		if !strings.Contains(got, tool) {
			t.Errorf("system prompt does not name %s", tool)
		}
	}
}

// The date is the one value in the prompt the clock moves, so where it lands
// is where a prefill cache is won or lost. At the day's granularity it moves
// at most once a day, and it must move on the first line and nowhere else: a
// running conversation keeps the same first tokens for a whole day, and a
// mid-day change would put a new token before the cached prefix and re-prefill
// every conversation at once.
func TestSystemCarriesTheDayOnTheFirstLine(t *testing.T) {
	without := System(SystemVars{Project: "/src/x", OS: "darwin"})
	if strings.Contains(without, "date") {
		t.Errorf("a prompt with no date names one: %q", without)
	}
	with := System(SystemVars{Project: "/src/x", OS: "darwin", Date: "2026-02-06"})
	want := strings.Replace(without, "on darwin.", "on darwin. Today's date is 2026-02-06.", 1)
	if with != want {
		t.Errorf("the date moved more than the first line:\n%q\nwant\n%q", with, want)
	}
}

func TestToolDescriptionsNameTheirArguments(t *testing.T) {
	if !strings.Contains(ToolRead(), "offset") || !strings.Contains(ToolRead(), "limit") {
		t.Errorf("read description omits its arguments: %q", ToolRead())
	}
	if !strings.Contains(ToolBash(), "exit code") {
		t.Errorf("bash description omits the exit code: %q", ToolBash())
	}
	if !strings.Contains(ToolGrep(), "text") || !strings.Contains(ToolGrep(), "name") || !strings.Contains(ToolGrep(), "path") {
		t.Errorf("grep description omits its arguments: %q", ToolGrep())
	}
	if !strings.Contains(ToolWebSearch(), "query") || !strings.Contains(ToolWebSearch(), "results") ||
		!strings.Contains(ToolWebSearch(), "full") || !strings.Contains(ToolWebSearch(), "since") {
		t.Errorf("web_search description omits its arguments: %q", ToolWebSearch())
	}
	if !strings.Contains(ToolEdit(), "old_string") || !strings.Contains(ToolEdit(), "new_string") {
		t.Errorf("edit description omits its arguments: %q", ToolEdit())
	}
	if !strings.Contains(ToolAskUserQuestion(), "questions") || !strings.Contains(ToolAskUserQuestion(), "options") ||
		!strings.Contains(ToolAskUserQuestion(), "multi_select") {
		t.Errorf("ask_user_question description omits its arguments: %q", ToolAskUserQuestion())
	}
}

// A boolean argument is a JSON literal, and a description that names one says
// how to write it.
func TestDescriptionsSayHowToWriteABoolean(t *testing.T) {
	const want = " is the JSON literal true or false, lowercase and unquoted"
	for _, c := range []struct {
		tool, flag string
		get        func() string
	}{
		{"bash", "background", ToolBash},
		{"edit", "replace_all", ToolEdit},
		{"web_search", "full", ToolWebSearch},
		{"subagent", "wait", ToolSubagent},
		{"ask_user_question", "multi_select", ToolAskUserQuestion},
	} {
		if got := c.get(); !strings.Contains(got, c.flag+want) {
			t.Errorf("%s does not say how to write %s: %q", c.tool, c.flag, got)
		}
	}
}

func TestSystemAppendsInstructions(t *testing.T) {
	base := System(SystemVars{Project: "/src/x", OS: "darwin", Tools: execTools})
	got := System(SystemVars{Project: "/src/x", OS: "darwin", Tools: execTools, Instructions: "Review Go, do not write it."})

	if !strings.HasPrefix(got, base) {
		t.Fatalf("instructions did not follow the built-in prompt: %q", got)
	}
	if !strings.HasSuffix(got, "Review Go, do not write it.") {
		t.Errorf("instructions are not last: %q", got)
	}
	for _, want := range []string{"/src/x", "darwin", "read", "bash"} {
		if !strings.Contains(got, want) {
			t.Errorf("appending dropped %q: %q", want, got)
		}
	}
}

func TestSystemWithoutInstructionsIsUnchanged(t *testing.T) {
	base := System(SystemVars{Project: "/src/x", OS: "darwin"})
	for _, in := range []string{"", "   ", "\n\t\n"} {
		if got := System(SystemVars{Project: "/src/x", OS: "darwin", Instructions: in}); got != base {
			t.Errorf("instructions %q changed the prompt:\n%q\nwant\n%q", in, got, base)
		}
	}
}

func TestSystemDoesNotParseInstructions(t *testing.T) {
	got := System(SystemVars{Project: "/src/x", OS: "darwin", Instructions: "Work in {{.Project}} and {{if"})
	if !strings.Contains(got, "{{.Project}} and {{if") {
		t.Errorf("instructions were not passed through verbatim: %q", got)
	}
}

// The rules are the project's own text, so the label names the file as it
// stands on disk and the content arrives verbatim, before the agent's
// instructions, which stay last.
func TestSystemCarriesProjectRules(t *testing.T) {
	base := System(SystemVars{Project: "/src/x", OS: "darwin", Tools: execTools})
	got := System(SystemVars{Project: "/src/x", OS: "darwin", Tools: execTools,
		Rules: "Answer in Latin.\nWork in {{.Project}} and {{if", RulesName: "agents.md",
		Instructions: "Review Go, do not write it."})

	if !strings.Contains(got, "Rules for this project, from agents.md at its root:") {
		t.Errorf("the label does not name the file as found: %q", got)
	}
	if !strings.Contains(got, "Answer in Latin.\nWork in {{.Project}} and {{if") {
		t.Errorf("the rules were not passed through verbatim: %q", got)
	}
	if !strings.HasPrefix(got, base) {
		t.Fatalf("the rules did not follow the built-in prompt: %q", got)
	}
	if !strings.HasSuffix(got, "Review Go, do not write it.") {
		t.Errorf("instructions are not last: %q", got)
	}
	if strings.Index(got, "Answer in Latin.") > strings.Index(got, "Review Go, do not write it.") {
		t.Errorf("the rules land after the instructions: %q", got)
	}
}

func TestSystemWithoutRulesIsUnchanged(t *testing.T) {
	base := System(SystemVars{Project: "/src/x", OS: "darwin"})
	for _, in := range []string{"", "   ", "\n\t\n"} {
		if got := System(SystemVars{Project: "/src/x", OS: "darwin", Rules: in, RulesName: "AGENTS.md"}); got != base {
			t.Errorf("rules %q changed the prompt:\n%q\nwant\n%q", in, got, base)
		}
	}
}

// The model's knowledge of the world ends where its training did, so the
// prompt says what may have changed since is checked with a tool rather than
// answered from memory. The line names no tool: a subagent that was not sent
// web_search must still read it, and read it without the promise of one.
func TestSystemSaysItsKnowledgeIsStale(t *testing.T) {
	got := System(SystemVars{Project: "/src/x", OS: "darwin", Tools: execTools})
	if !strings.Contains(got, "goes stale") || !strings.Contains(got, "verify it with a tool") {
		t.Errorf("prompt does not say its knowledge is stale and what to do about it: %q", got)
	}
}

// The prompt names the tools that were sent and no others, or the model
// reaches for one it does not have.
func TestSystemNamesOnlyTheToolsInTheRequest(t *testing.T) {
	full := System(SystemVars{Project: "/src/x", OS: "darwin", CanAsk: true, CanMessage: true, CanSearch: true,
		Agents: []AgentBrief{{Name: "Reviewer", Slots: 1}},
		Tools:  append(append([]string(nil), execTools...), "web_search", "ask_user_question", "subagent", "send_message")})
	for _, name := range []string{"ask_user_question", "subagent", "send_message", "web_search"} {
		if !strings.Contains(full, name) {
			t.Errorf("prompt does not name %s: %q", name, full)
		}
	}

	child := System(SystemVars{Project: "/src/x", OS: "darwin", CanMessage: true,
		Launcher: "sess_aaaaaaaaaaaaaaaa", Tools: append(append([]string(nil), execTools...), "send_message")})
	for _, name := range []string{"ask_user_question", "subagent", "web_search"} {
		if strings.Contains(child, name) {
			t.Errorf("a subagent's prompt names %s, which it was not sent: %q", name, child)
		}
	}
	if !strings.Contains(child, "send_message") || !strings.Contains(child, "sess_aaaaaaaaaaaaaaaa") {
		t.Errorf("a subagent's prompt does not give its launcher's handle or the tool that reaches it: %q", child)
	}
}

func TestSystemListsTheAgentsWithTheirRoles(t *testing.T) {
	got := System(SystemVars{Project: "/src/x", OS: "darwin", CanAsk: true, Tools: append(append([]string(nil), execTools...), "subagent"),
		Agents: []AgentBrief{
			{Name: "Reviewer", Role: "Reviews Go and does not write it.", Slots: 1},
			{Name: "Searcher", Slots: 2},
		}})
	for _, want := range []string{"- Reviewer (up to 1 at a time): Reviews Go and does not write it.", "- Searcher (up to 2 at a time)"} {
		if !strings.Contains(got, want) {
			t.Errorf("prompt omits %q: %q", want, got)
		}
	}
	if strings.Contains(got, "Searcher:") {
		t.Errorf("an agent with no role got an empty one: %q", got)
	}
	if strings.Contains(got, "{{") {
		t.Errorf("prompt left a template action: %q", got)
	}
}

// A model told to start tasks together needs the number to stop at, or it
// writes four calls at an agent that answers one at a time. The number comes
// from stored config, so the list is the same tokens every turn.
func TestSystemBoundsTheRunsOneAgentTakes(t *testing.T) {
	got := System(SystemVars{Project: "/src/x", OS: "darwin", Tools: append(append([]string(nil), execTools...), "subagent"),
		Agents: []AgentBrief{
			{Name: "Engineer", Role: "Full end to end implementation.", Slots: 4},
			{Name: "Reviewer", Role: "Reviews a diff for correctness.", Slots: 1},
		}})
	for _, want := range []string{
		"- Engineer (up to 4 at a time): Full end to end implementation",
		"- Reviewer (up to 1 at a time): Reviews a diff for correctness.",
		"up to the number named for an agent",
		"A launch past that number is refused",
	} {
		if !strings.Contains(got, want) {
			t.Errorf("prompt omits %q: %q", want, got)
		}
	}
}

// An agent is chosen on what it is for, so what it runs is not in the prompt.
// The list carries a name, a description and a number, and nothing else.
func TestSystemDoesNotNameTheModelBehindAnAgent(t *testing.T) {
	got := System(SystemVars{Project: "/src/x", OS: "darwin", Tools: append(append([]string(nil), execTools...), "subagent"),
		Agents: []AgentBrief{
			{Name: "Reviewer", Role: "Reviews Go and does not write it.", Slots: 1},
		}})
	if !strings.Contains(got, "- Reviewer (up to 1 at a time): Reviews Go and does not write it.\n") {
		t.Errorf("the line is not the name, the description and the number alone: %q", got)
	}
}

// A name or a role is a value like the instructions are, so a template action
// inside one is text.
func TestSystemDoesNotParseAgentNames(t *testing.T) {
	got := System(SystemVars{Project: "/src/x", OS: "darwin",
		Tools:    append(append([]string(nil), execTools...), "subagent", "send_message"),
		Agents:   []AgentBrief{{Name: "{{.Project}}", Role: "{{if", Slots: 1}},
		Launcher: "{{range}}"})
	for _, want := range []string{"{{.Project}}", "{{if", "{{range}}"} {
		if !strings.Contains(got, want) {
			t.Errorf("%q was not passed through verbatim: %q", want, got)
		}
	}
}

// The panel that draws a written page or figure is in the UI that shows the
// person's conversation, so only a session with no launcher is told about it.
func TestSystemNamesDrawingsOnlyForTheMainAgent(t *testing.T) {
	main := System(SystemVars{Project: "/src/x", OS: "darwin", Tools: execTools})
	for _, want := range []string{"prototype", "write", ".html", ".svg", "backticks"} {
		if !strings.Contains(main, want) {
			t.Errorf("prompt does not say %q about showing a file: %q", want, main)
		}
	}
	if strings.Contains(main, "```name.ext") {
		t.Errorf("prompt still presents whole files as fences: %q", main)
	}
	child := System(SystemVars{Project: "/src/x", OS: "darwin", Launcher: "sess_aaaaaaaaaaaaaaaa"})
	if strings.Contains(child, "opens beside the conversation") {
		t.Errorf("a subagent's prompt says its files are drawn, but nobody sees them: %q", child)
	}
}

// A session that hands work to nobody and was launched by nobody reads the
// prompt the harness sent before either was possible.
func TestSystemWithoutAgentsIsUnchanged(t *testing.T) {
	base := System(SystemVars{Project: "/src/x", OS: "darwin", CanAsk: true})
	if strings.Contains(base, "subagent") || strings.Contains(base, "send_message") {
		t.Errorf("prompt names a tool that was not sent: %q", base)
	}
	got := System(SystemVars{Project: "/src/x", OS: "darwin", CanAsk: true, Agents: nil, Launcher: ""})
	if got != base {
		t.Errorf("empty agents changed the prompt:\n%q\nwant\n%q", got, base)
	}
}

// execTools is the list an execute turn with nothing optional sends.
var execTools = []string{"read", "grep", "write", "edit", "todo_write", "bash"}

// allTools is the full toolset, in the order the model sees it.
var allTools = []string{"read", "grep", "web_search", "write", "edit", "todo_write", "ask_user_question", "write_plan", "exit_plan_mode", "subagent", "send_message", "bash"}

// Plan mode's rules are a message of their own, so the system prompt is the
// same in both modes, and they name exit_plan_mode only when it is offered.
func TestPlanModeRulesAreAMessage(t *testing.T) {
	sys := System(SystemVars{Project: "/src/x", OS: "darwin", Tools: execTools})
	if strings.Contains(sys, "plan mode") {
		t.Errorf("the system prompt speaks of plan mode: %q", sys)
	}
	rules := ModePlan(true, false, 1, false)
	if !strings.Contains(rules, "plan mode") || !strings.Contains(rules, "exit_plan_mode") || !strings.Contains(rules, "write_plan") {
		t.Errorf("the plan rules are missing: %q", rules)
	}
	child := ModePlan(false, false, 1, false)
	if strings.Contains(child, "exit_plan_mode") || strings.Contains(child, "write_plan") {
		t.Errorf("a subagent in plan mode is told to submit a plan: %q", child)
	}
	if !strings.Contains(ModeExecute(), "execute mode") {
		t.Errorf("the execute line = %q", ModeExecute())
	}
}

// An approved plan is carried in the message that approved it, and past a
// compaction on its own.
func TestTheApprovedPlanIsCarried(t *testing.T) {
	plan := Plan(PlanVars{Title: "Sort the list", Goal: "Newest first.",
		Code: []string{"list.go: reverse the sort"}, Tests: []string{"list_test.go: newest is first"},
		Validation: []string{"go test ./..."}, Migration: "None", Risks: []string{"Callers that expect oldest first"},
		Steps: []string{"Reverse it", "Test it"}, Open: []string{"Ties?"}})
	for _, want := range []string{"Plan: Sort the list", "Goal: Newest first.", "Code:\n- list.go: reverse the sort",
		"Tests:\n- list_test.go: newest is first", "Validation:\n- go test ./...", "Migration: None",
		"Risks:\n- Callers that expect oldest first", "Steps:\n- Reverse it\n- Test it", "Open:\n- Ties?"} {
		if !strings.Contains(plan, want) {
			t.Errorf("the plan does not carry %q:\n%s", want, plan)
		}
	}
	got := PlanApproved("Sort the list", plan, false)
	if !strings.Contains(got, `"Sort the list"`) || !strings.Contains(got, plan) {
		t.Errorf("the kickoff message = %q", got)
	}
	if got := PlanCarried(plan); !strings.Contains(got, plan) {
		t.Errorf("the carried plan = %q", got)
	}
}

func TestCompactionCarriesAnOpenPlan(t *testing.T) {
	const head = "This conversation was compacted. The summary below replaces the messages before it.\n\nSummary of earlier work:\n\ndid x\n\n"
	const tail = "Take this summary as what you already know, and continue the work without restating it."
	if got, want := Compaction(CompactionVars{Summary: "did x"}), head+tail; got != want {
		t.Errorf("without a plan = %q, want %q", got, want)
	}
	got := Compaction(CompactionVars{Summary: "did x", Todos: "1 of 2 done\n- [x] read\n- [ ] write\n"})
	want := head + "Your todo list when this summary was written:\n1 of 2 done\n- [x] read\n- [ ] write\n\n" + tail
	if got != want {
		t.Errorf("with a plan = %q, want %q", got, want)
	}
}

func TestCompactionNamesTheLastUserMessage(t *testing.T) {
	got := Compaction(CompactionVars{Summary: "did x", LastUser: "just ack", Kept: true})
	if !strings.HasPrefix(got, "This conversation was compacted. The summary below replaces the messages before it, and the messages after it are kept word for word.") {
		t.Errorf("the kept framing is missing: %q", got)
	}
	if !strings.Contains(got, "The last message the user sent before the compaction:\n\njust ack\n\n") {
		t.Errorf("the last user message is missing: %q", got)
	}
}

// A withheld tool is not named: the prompt speaks only of the tools the turn
// sends, so a minimal toolset loses the search guidance. And when the list is
// short, the prompt says that the rules and the history may still name the
// tools it does not have, since the rules arrive verbatim and are not gated.
func TestThePromptNamesOnlyTheToolsItSends(t *testing.T) {
	const note = "The rules or this history may name a tool that is not in that list: it is not yours, so do not reach for it."
	minimal := System(SystemVars{Project: "/src/x", OS: "darwin", Tools: []string{"read", "write", "edit", "bash"}, NotAllTools: true})
	if !strings.Contains(minimal, "Tools: read, write, edit, bash.") {
		t.Errorf("the minimal prompt does not name its tools: %q", minimal)
	}
	if !strings.Contains(minimal, note) {
		t.Errorf("a short list does not warn that the rules may name the rest: %q", minimal)
	}
	for _, withheld := range []string{"grep", "web_search", "ask_user_question", "todo_write", "subagent"} {
		if strings.Contains(minimal, withheld) {
			t.Errorf("the minimal prompt names %s, which it does not send: %q", withheld, minimal)
		}
	}
	if strings.Contains(minimal, "todo_write plan") {
		t.Errorf("the minimal prompt keeps the todo line: %q", minimal)
	}
	full := System(SystemVars{Project: "/src/x", OS: "darwin", Tools: allTools})
	if !strings.Contains(full, "Tools: read, grep, web_search, write, edit, todo_write, ask_user_question, write_plan, exit_plan_mode, subagent, send_message, bash.") {
		t.Errorf("the full prompt does not name every tool: %q", full)
	}
	if strings.Contains(full, note) {
		t.Errorf("the full list carries the warning for a short one: %q", full)
	}
}

// Every plan assigns its files to agents, and what the prompt says follows how
// many agents can work at once.
func TestExecutionSectionFollowsTheSlots(t *testing.T) {
	alone := ModePlan(true, false, 1, false)
	if !strings.Contains(alone, "all the work is agent 0's") || strings.Contains(alone, "can work at the same time") {
		t.Errorf("a plan with one slot:\n%s", alone)
	}
	three := ModePlan(true, false, 3, false)
	if !strings.Contains(three, "Agents 1 to 2 can work at the same time") || !strings.Contains(three, "up to 3 agents") {
		t.Errorf("a plan with three slots:\n%s", three)
	}
	plan := Plan(PlanVars{Title: "T", Goal: "G", Execution: []string{"agent 1: draws the sky in sky.js"}})
	if !strings.Contains(plan, "Execution:\n- agent 1: draws the sky in sky.js") {
		t.Errorf("plan = %q", plan)
	}
	if got := PlanApproved("T", plan, true); !strings.Contains(got, "writing each one's brief from its entry") {
		t.Errorf("approved = %q", got)
	}
	if got := PlanApproved("T", plan, false); strings.Contains(got, "writing each one's brief") {
		t.Errorf("approved = %q", got)
	}
}

// The head of the prompt says what a subagent call does when it does not say,
// and tells the agent not to wait for one that runs in the background.
func TestSystemSaysWhetherSubagentCallsWait(t *testing.T) {
	v := SystemVars{Agents: []AgentBrief{{Name: "Reviewer", Slots: 2}}, Tools: []string{"subagent"}}
	if got := System(v); !strings.Contains(got, "starts the agent in the background") || !strings.Contains(got, "Do not wait for a background agent") {
		t.Errorf("background default:\n%s", got)
	}
	v.SubagentWait = true
	if got := System(v); !strings.Contains(got, "waits for the agent's result unless it sets wait to false") || strings.Contains(got, "Do not wait for a background agent") {
		t.Errorf("waiting default:\n%s", got)
	}
}

func TestSystemDescribesAMoveOutOfAScratchFolder(t *testing.T) {
	got := System(SystemVars{Project: "/src/x", OS: "darwin", Moved: &Moved{
		From:    "/scratch/a",
		Carried: store.Carried{To: "/src/x", Copied: 3, Dependencies: 1, Attrs: 2},
	}})
	for _, want := range []string{"a folder the app made for it, /scratch/a, before it moved to /src/x.",
		"The app copied 3 files from it to /src/x", "1 dependency folders", "The app keeps that folder",
		"2 were copied without their extended attributes, resource fork or access permissions."} {
		if !strings.Contains(got, want) {
			t.Errorf("system prompt lacks %q:\n%s", want, got)
		}
	}
	full := System(SystemVars{Project: "/src/x", OS: "darwin", Moved: &Moved{
		From: "/scratch/a", Carried: store.Carried{To: "/src/x", Copied: 3}}})
	if strings.Contains(full, "keeps that folder") {
		t.Errorf("a full copy is said to keep the folder:\n%s", full)
	}
}

// A scratch conversation without change_directory is told who can move it:
// the conversation that launched it, or, with no launcher, a new one.
func TestScratchWithoutAMoveNamesWhoCanMove(t *testing.T) {
	sub := System(SystemVars{Project: "/s", OS: "darwin", Scratch: true, Launcher: "lead"})
	if !strings.Contains(sub, "move the conversation that launched you") {
		t.Errorf("a subagent is not pointed at its launcher:\n%s", sub)
	}
	top := System(SystemVars{Project: "/s", OS: "darwin", Scratch: true})
	if strings.Contains(top, "launched you") || !strings.Contains(top, "start a conversation in that project") {
		t.Errorf("a conversation with no launcher is told of one:\n%s", top)
	}
}

// The scratch block says nothing a run in its launcher's folder, or an older
// folder that is kept, would make untrue.
func TestScratchBlockHoldsForARunAndAKeptFolder(t *testing.T) {
	for _, v := range []SystemVars{
		{Project: "/s", OS: "darwin", Scratch: true},
		{Project: "/s", OS: "darwin", Scratch: true, Launcher: "lead"},
	} {
		got := System(v)
		if !strings.Contains(got, "Your working directory is /s, the workspace for this conversation and its runs.") {
			t.Errorf("the block does not name the workspace:\n%s", got)
		}
		for _, untrue := range []string{"starts empty", "deleted with the conversation"} {
			if strings.Contains(got, untrue) {
				t.Errorf("the block says %q:\n%s", untrue, got)
			}
		}
	}
}

// Plan mode in a no-folder conversation reads a project through
// request_directory, since the move waits for the plan's approval.
func TestPlanModeInScratchReadsThroughAccess(t *testing.T) {
	if got := ModePlan(true, false, 1, true); !strings.Contains(got, "call request_directory with its absolute path") {
		t.Errorf("plan mode in a scratch folder does not name request_directory:\n%s", got)
	}
	if got := ModePlan(true, false, 1, false); strings.Contains(got, "request_directory") {
		t.Errorf("plan mode with a project names request_directory:\n%s", got)
	}
}

// change_directory is for a project the conversation is not in yet, so a
// conversation already in one is not invited to move.
func TestChangeDirectoryIsForAProjectNotYetIn(t *testing.T) {
	if got := ToolChangeDirectory(); !strings.Contains(got, "an existing project this conversation is not in yet") {
		t.Errorf("change_directory does not limit itself to a project not yet in:\n%s", got)
	}
}
