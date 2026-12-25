//! What a step row calls a transcript item, and the one line it says about it.

use crate::format::{describe_command, first_line, first_sentence, k, latest_sentence};
use crate::question::asked;
use client::plan::sections_of;
use client::protocol::{ProcessStatus, TodoStatus};
use client::tools;
use client::{Todo, ToolItem, TranscriptItem as Item};
use serde_json::{Map, Value};

/// A string argument of a tool call, or empty.
pub fn string_arg<'a>(item: &'a Item, key: &str) -> &'a str {
    item.as_tool().map_or("", |t| arg(t, key))
}

fn arg<'a>(t: &'a ToolItem, key: &str) -> &'a str {
    t.args.get(key).and_then(Value::as_str).unwrap_or("")
}

/// What grep and web_search were asked for.
pub fn search_query(item: &Item) -> String {
    let Some(t) = item.as_tool() else {
        return String::new();
    };
    if t.name == tools::WEB_SEARCH {
        return arg(t, "query").to_owned();
    }
    if t.name != tools::GREP {
        return String::new();
    }
    let (text, name, path) = (
        arg(t, "text"),
        arg(t, "name"),
        client::js::trim(arg(t, "path")),
    );
    let mut out = match (text.is_empty(), name.is_empty()) {
        (false, false) => format!("{text} in {name}"),
        (false, true) => text.to_owned(),
        _ => name.to_owned(),
    };
    if !path.is_empty() {
        out.push_str(&format!(" under {path}"));
    }
    out
}

/// A call refused or failed before it ran carries the error as its output.
pub fn step_failed(item: &Item) -> bool {
    item.as_tool().is_some_and(|t| {
        !t.running && t.meta.as_ref().and_then(|m| m.get("error")) == Some(&Value::Bool(true))
    })
}

/// The list a todo_write call wrote, from its arguments.
pub fn todos_of(item: &Item) -> Vec<Todo> {
    let Some(t) = item.as_tool().filter(|t| t.name == tools::TODO_WRITE) else {
        return Vec::new();
    };
    t.args
        .get("todos")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .map(|o| Todo {
            content: o
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            status: match o.get("status").and_then(Value::as_str) {
                Some("in_progress") => TodoStatus::InProgress,
                Some("completed") => TodoStatus::Completed,
                _ => TodoStatus::Pending,
            },
        })
        .filter(|t| !t.content.is_empty())
        .collect()
}

/// The server and tool of an MCP call.
pub fn mcp_of(name: &str, meta: Option<&Map<String, Value>>) -> Option<(String, String)> {
    let rest = name.strip_prefix("mcp__")?;
    let said = |k: &str| meta.and_then(|m| m.get(k)).and_then(Value::as_str);
    if let (Some(server), Some(tool)) = (said("server"), said("tool")) {
        return Some((server.to_owned(), tool.to_owned()));
    }
    let (server, tool) = rest.split_once("__").unwrap_or((rest, ""));
    Some((server.to_owned(), tool.to_owned()))
}

fn mcp_parts(item: &Item) -> Option<(String, String)> {
    item.as_tool()
        .and_then(|t| mcp_of(&t.name, t.meta.as_ref()))
}

/// The word a step row opens with.
pub fn step_name(item: &Item) -> String {
    let word = match item {
        Item::Reasoning(_) => "Think",
        Item::Permission(_) => "Permission",
        Item::Compaction(_) => "Compacted",
        Item::Error(_) => "Error",
        Item::Proc(_) => "Process",
        Item::Report(_) => "Answer",
        Item::Tool(t) => {
            if let Some((server, _)) = mcp_parts(item) {
                return server;
            }
            match t.name.as_str() {
                tools::READ => "Read",
                tools::READ_IMAGE => "View",
                tools::GREP => "Find",
                tools::WEB_SEARCH => "Search",
                tools::WRITE => "Write",
                tools::EDIT => "Edit",
                tools::REMEMBER => "Memory",
                tools::SCHEDULE => "Routine",
                tools::TODO_WRITE | tools::EXIT_PLAN_MODE => "Plan",
                tools::ASK_USER_QUESTION => "Question",
                tools::WRITE_PLAN => "Draft",
                tools::SUBAGENT => "Agent",
                tools::SEND_MESSAGE => "Message",
                _ => "Shell",
            }
        }
        _ => "Step",
    };
    word.to_owned()
}

/// The line after the name. `plan_title` names the plan an exit_plan_mode call
/// puts up.
pub fn step_desc(item: &Item, live: bool, plan_title: &str) -> String {
    match item {
        Item::Reasoning(r) => (if live {
            latest_sentence(&r.text)
        } else {
            first_sentence(&r.text)
        })
        .to_owned(),
        Item::Permission(p) => p.command.clone(),
        Item::Compaction(c) => format!("{} to {}", k(c.before), k(c.after)),
        Item::Error(e) => first_sentence(&e.message).to_owned(),
        Item::Report(r) if r.agent.is_empty() => r.title.clone(),
        Item::Report(r) => format!("{}: {}", r.agent, r.title),
        Item::Proc(p) if p.status == ProcessStatus::Stopped => format!("{} was stopped", p.proc),
        Item::Proc(p) => match p.exit_code {
            None => format!("{} ended", p.proc),
            Some(code) => format!("{} exited with code {code}", p.proc),
        },
        Item::Tool(t) => tool_desc(item, t, plan_title),
        _ => String::new(),
    }
}

fn tool_desc(item: &Item, t: &ToolItem, plan_title: &str) -> String {
    if step_failed(item) {
        return first_line(&t.output).to_owned();
    }
    if let Some((_, tool)) = mcp_parts(item) {
        return tool;
    }
    match t.name.as_str() {
        tools::TODO_WRITE => {
            let todos = todos_of(item);
            let done = todos
                .iter()
                .filter(|t| t.status == TodoStatus::Completed)
                .count();
            format!("{done} of {} done", todos.len())
        }
        tools::GREP | tools::WEB_SEARCH => search_query(item),
        tools::ASK_USER_QUESTION => {
            let qs = asked(&t.args);
            if qs.len() > 1 {
                format!("{} questions", qs.len())
            } else {
                qs.first().map(|q| q.question.clone()).unwrap_or_default()
            }
        }
        tools::EXIT_PLAN_MODE => plan_title.to_owned(),
        tools::WRITE_PLAN => sections_of(&t.args).join(", "),
        tools::SUBAGENT => {
            let (to, title) = (arg(t, "agent"), arg(t, "title"));
            if to.is_empty() {
                title.to_owned()
            } else {
                format!("{to}: {title}")
            }
        }
        tools::SEND_MESSAGE => arg(t, "text").to_owned(),
        tools::REMEMBER => {
            let forget = if t.args.get("forget") == Some(&Value::Bool(true)) {
                "Forget: "
            } else {
                ""
            };
            format!("{forget}{}", arg(t, "note"))
        }
        tools::SCHEDULE => arg(t, "name").to_owned(),
        _ => match arg(t, "path") {
            "" => describe_command(arg(t, "command")).to_owned(),
            path => path.to_owned(),
        },
    }
}
