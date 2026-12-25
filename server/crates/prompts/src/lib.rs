//! Every string sent to a model, as markdown embedded by name, so a missing
//! file fails the build rather than a turn. JSON schemas are not here, since
//! they are structure rather than prose.

mod template;

use template::{Value, render};

const BLANK: [char; 4] = [' ', '\t', '\r', '\n'];

macro_rules! file {
    ($name:literal) => {
        include_str!(concat!("text/", $name)).trim_end_matches(BLANK)
    };
}

macro_rules! fill {
    ($name:literal, $($field:ident: $value:expr),* $(,)?) => {
        render(file!($name), vec![$((stringify!($field), Value::from($value))),*])
    };
}

macro_rules! plain {
    ($($fn:ident = $name:literal;)*) => {
        $(pub fn $fn() -> &'static str {
            file!($name)
        })*
    };
}

plain! {
    mode_execute = "mode_execute.md";
    tool_read = "tool_read.md";
    tool_read_image = "tool_read_image.md";
    tool_grep = "tool_grep.md";
    tool_web_search = "tool_web_search.md";
    tool_write = "tool_write.md";
    tool_edit = "tool_edit.md";
    tool_bash = "tool_bash.md";
    tool_processes = "tool_processes.md";
    tool_remember = "tool_remember.md";
    tool_schedule = "tool_schedule.md";
    tool_todo_write = "tool_todo_write.md";
    tool_ask_user_question = "tool_ask_user_question.md";
    tool_subagent = "tool_subagent.md";
    tool_send_message = "tool_send_message.md";
    tool_exit_plan_mode = "tool_exit_plan_mode.md";
    tool_write_plan = "tool_write_plan.md";
    budget_spent = "budget_spent.md";
    not_run = "not_run.md";
    outcome_unknown = "outcome_unknown.md";
    task_cut = "task_cut.md";
    task_stopped = "task_stopped.md";
    task_failed = "task_failed.md";
    task_silent = "task_silent.md";
    tool_stopped = "tool_stopped.md";
    tool_crashed = "tool_crashed.md";
    no_commands = "no_commands.md";
    note_saved = "note_saved.md";
    note_removed = "note_removed.md";
    no_answer = "no_answer.md";
}

fn trimmed(mut s: String) -> String {
    s.truncate(s.trim_end_matches(BLANK).len());
    s
}

/// One agent as the prompt names it to another. The model behind it is not
/// named, since an agent is chosen on what it is for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgentBrief {
    pub name: String,
    /// The one line saying what the agent is for.
    pub role: String,
    /// How many runs one reply may start on that agent at once. Read from
    /// stored config, so the line is the same tokens each turn.
    pub slots: i64,
}

/// The values the system prompt takes. Every string is inserted as a value and
/// never parsed, so a template action inside one is text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemVars {
    pub project: String,
    pub os: String,
    /// The calendar day, YYYY-MM-DD in the host's zone, or empty. Anything
    /// finer than a day would move the first tokens of every request and lose
    /// the model's prompt cache.
    pub date: String,
    /// The agents this session may hand work to.
    pub agents: Vec<AgentBrief>,
    /// What a subagent call does when it does not say: wait, or run in the background.
    pub subagent_wait: bool,
    /// The handle of the session that gave this one its task, empty when a person did.
    pub launcher: String,
    /// The agent's own text, which stays last.
    pub instructions: String,
    /// The notes the session holds.
    pub memory: Vec<String>,
    /// The project's rules file and its name as it stands on disk.
    pub rules: String,
    pub rules_name: String,
    /// The tools this turn's request carries, in the order sent.
    pub tools: Vec<String>,
    /// The list above is short of every tool there is, so the rules or the
    /// history may name one the model cannot reach.
    pub not_all_tools: bool,
    /// The MCP servers whose tools this turn carries.
    pub mcp_servers: Vec<String>,
}

/// The system prompt. It is the same in every mode, so a mode switch leaves
/// the head of the prompt as it was. Rules of whitespace alone are left out.
pub fn system(v: &SystemVars) -> String {
    let body = trimmed(fill!("system_execute.md", Tools: &v.tools, Launcher: &v.launcher));
    let agents = v.agents.iter().map(|a| {
        Value::Record(vec![
            ("Name", Value::from(&a.name)),
            ("Role", Value::from(&a.role)),
            ("Slots", Value::Int(a.slots)),
        ])
    });
    trimmed(render(
        file!("system.md"),
        vec![
            ("Project", Value::from(&v.project)),
            ("OS", Value::from(&v.os)),
            ("Date", Value::from(&v.date)),
            ("Tools", Value::from(&v.tools)),
            ("ToolsLine", Value::from(&v.tools.join(", "))),
            ("NotAllTools", Value::from(v.not_all_tools)),
            ("MCPLine", Value::from(&v.mcp_servers.join(", "))),
            ("Body", Value::from(&body)),
            ("Agents", Value::List(agents.collect())),
            ("SubagentWait", Value::from(v.subagent_wait)),
            ("Launcher", Value::from(&v.launcher)),
            ("Rules", Value::from(v.rules.trim())),
            ("RulesName", Value::from(&v.rules_name)),
            ("Memory", Value::from(&v.memory)),
            ("Instructions", Value::from(&v.instructions)),
        ],
    ))
}

/// A plan as the model is shown it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanVars {
    pub title: String,
    pub goal: String,
    pub code: Vec<String>,
    pub tests: Vec<String>,
    pub validation: Vec<String>,
    pub migration: String,
    pub risks: Vec<String>,
    pub steps: Vec<String>,
    pub execution: Vec<String>,
    pub open: Vec<String>,
    pub preview: String,
}

pub fn plan(v: &PlanVars) -> String {
    trimmed(fill!("plan.md",
        Title: &v.title, Goal: &v.goal, Code: &v.code, Tests: &v.tests, Validation: &v.validation,
        Migration: &v.migration, Risks: &v.risks, Steps: &v.steps, Execution: &v.execution,
        Open: &v.open, Preview: &v.preview,
    ))
}

/// Sends a turn back to an approved plan it stopped short of, naming how much
/// is left and the step to take next.
pub fn plan_continue(left: usize, total: usize, next: &str) -> String {
    trimmed(fill!("plan_continue.md", Left: left as i64, Total: total as i64, Next: next))
}

/// The message that starts the turn carrying out a plan. It carries the plan
/// as `plan` renders it, so the plan is in the history from its approval.
pub fn plan_approved(title: &str, plan: &str, execution: bool) -> String {
    trimmed(fill!("plan_approved.md", Title: title, Plan: plan, Execution: execution))
}

/// An approved plan carried past the compaction that summarised the message it
/// was approved in.
pub fn plan_carried(plan: &str) -> String {
    trimmed(fill!("plan_carried.md", Plan: plan))
}

/// Plan mode's rules, carried in the first message sent in it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlanMode {
    /// The session answers to a person, so it writes a plan.
    pub can_ask: bool,
    /// ask_user_question is sent.
    pub question: bool,
    /// web_search is sent.
    pub can_search: bool,
    /// How many agents the plan may use at once, the planner being agent 0.
    pub slots: i64,
}

pub fn mode_plan(v: PlanMode) -> String {
    trimmed(fill!("mode_plan.md",
        CanAsk: v.can_ask, Question: v.question, CanSearch: v.can_search,
        Slots: v.slots, Last: v.slots - 1,
    ))
}

/// Asks for the summary a compaction keeps. kept says the latest messages stay
/// as they are, so the summary covers what came before them.
pub fn compact(kept: bool) -> String {
    trimmed(fill!("compact.md", Kept: kept))
}

/// The message a summary is sent back as.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompactionVars {
    pub summary: String,
    pub todos: String,
    /// What the summarised messages held that the work still needs: plan
    /// mode's rules, or the approved plan.
    pub carry: String,
    pub last_user: String,
    /// Messages follow the summary word for word.
    pub kept: bool,
}

pub fn compaction(v: &CompactionVars) -> String {
    fill!("compaction.md",
        Summary: &v.summary, Todos: &v.todos, Carry: &v.carry, LastUser: &v.last_user, Kept: v.kept,
    )
}

/// One agent's message to another. A message from a person carries no such
/// line, so this says which of the two a turn is answering.
pub fn message(from: &str, session: &str, text: &str) -> String {
    trimmed(fill!("message.md", From: from, Session: session, Text: text))
}

/// What the model is told about a call the user refused.
pub fn denial(reason: &str) -> String {
    trimmed(fill!("denial.md", Reason: reason.trim()))
}

/// The line a tool result carries while the plan has steps left, naming the
/// step in hand.
pub fn todo_note(next: &str) -> String {
    trimmed(fill!("todo_note.md", Next: next))
}

/// Added to the result of a call made count times in a row unchanged. firm
/// adds the line for a model that keeps on.
pub fn repeat(tool: &str, count: usize, firm: bool) -> String {
    trimmed(fill!("repeat.md", Tool: tool, Count: count as i64, Firm: firm))
}

/// Added to a read of a file read count times in a row, whatever the ranges.
pub fn reread(path: &str, count: usize) -> String {
    trimmed(fill!("reread.md", Path: path, Count: count as i64))
}

/// The result of a subagent call that does not wait. `slots` is zero for an
/// agent without a limit.
pub fn subagent_started(agent: &str, session: &str, busy: i64, slots: i64) -> String {
    fill!("subagent_started.md", Agent: agent, Session: session, Busy: busy, Slots: slots)
}

/// The result of a waiting subagent call that was stopped first.
pub fn subagent_unfinished(agent: &str) -> String {
    fill!("subagent_unfinished.md", Agent: agent)
}

/// The result of a message to another agent. `queued` says it joined a turn.
pub fn message_sent(queued: bool) -> String {
    fill!("message_sent.md", Queued: queued)
}

/// The answer to a call that names no tool there is.
pub fn no_such_tool(name: &str) -> String {
    fill!("no_such_tool.md", Name: name)
}

/// Refuses a tool the mode of the turn does not run.
pub fn tool_not_in_mode(name: &str, mode: &str) -> String {
    fill!("tool_not_in_mode.md", Name: name, Mode: mode)
}

/// Refuses a tool the session's toolset leaves out.
pub fn tool_not_in_toolset(name: &str, toolset: &str) -> String {
    fill!("tool_not_in_toolset.md", Name: name, Toolset: toolset)
}

/// Refuses a tool the turn did not send for any other reason.
pub fn tool_not_offered(name: &str) -> String {
    fill!("tool_not_offered.md", Name: name)
}

/// The result of putting a plan to the user. `changes` is what they asked for,
/// empty when they named nothing.
pub fn plan_verdict(approved: bool, changes: &str) -> String {
    fill!("plan_verdict.md", Approved: approved, Changes: changes)
}

/// The result of writing sections of a plan. `empty` lists those still to write.
pub fn plan_written(wrote: &str, empty: &str) -> String {
    fill!("plan_written.md", Wrote: wrote, Empty: empty)
}

/// What a finished command sends back to the conversation. `cut` says earlier
/// lines of its output were left out.
pub fn exit_notice(
    id: &str,
    command: &str,
    stopped: bool,
    code: i64,
    lines: &[String],
    cut: bool,
) -> String {
    fill!("exit_notice.md",
        ID: id, Command: command, Stopped: stopped, Code: code, Lines: lines, Cut: cut,
    )
}

/// What a subagent call waited for, as its tool result.
pub fn subagent_result(agent: &str, text: &str) -> String {
    trimmed(fill!("subagent_result.md", Agent: agent, Text: text))
}

/// One file the user attached.
pub fn attachment(path: &str, content: &str) -> String {
    fill!("attachment.md", Path: path, Content: content)
}

/// Stands in for an attached file the model server was not sent, and says why.
pub fn not_sent(name: &str, reason: &str) -> String {
    fill!("not_sent.md", Name: name, Reason: reason)
}

/// The result of a bash call whose command moved to the background before it
/// ended. why opens the sentence; output is what it has printed so far.
pub fn bash_moved(why: &str, id: &str, pid: i64, output: &str) -> String {
    fill!("bash_moved.md", Why: why, ID: id, PID: pid, Output: output)
}

/// The result of a bash call started in the background. spill is the file
/// holding its whole output, empty when there is none.
pub fn bash_started(id: &str, pid: i64, spill: &str) -> String {
    trimmed(fill!("bash_started.md", ID: id, PID: pid, Spill: spill))
}

/// Asks for a commit message for a diff. recent is the newest subjects in the
/// repository, and cut says the diff was shortened to fit.
pub fn commit_message(diff: &str, recent: &[String], cut: bool) -> String {
    fill!("commit_message.md", Diff: diff, Recent: recent, Cut: cut)
}

/// Asks for a name for the task the opening message describes. It carries that
/// message, so it can be asked before the conversation exists.
pub fn title(text: &str) -> String {
    fill!("title.md", Text: text)
}
