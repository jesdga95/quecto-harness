//! The steps the model keeps, and the line that carries the one in hand.

use crate::Engine;
use crate::session::Session;
use store::{Plan, Todo};
use tools::args::{Failure, field_error, read};

/// A model that writes more than this is not planning.
pub(crate) const MAX_TODOS: usize = 20;

const PENDING: &str = "pending";
const IN_PROGRESS: &str = "in_progress";
const COMPLETED: &str = "completed";

tools::args! {
    pub struct TodoArg("store.Todo") {
        pub content: String => "content",
        pub status: String => "status",
    }
    pub struct TodoArgs("struct { Todos []store.Todo \"json:\\\"todos\\\"\" }") {
        pub todos: Option<Vec<TodoArg>> => "todos",
    }
}

impl Engine {
    pub(crate) fn write_todos(&self, s: &Session, raw: &str) -> Result<tools::Outcome, String> {
        let todos = parse_todos(raw)?;
        check_order(&todos)?;
        s.lock().doc.todos.clone_from(&todos);
        self.publish_todos(&s.id, &todos);
        Ok(tools::Outcome {
            output: render_todos(&todos),
            ..tools::Outcome::default()
        })
    }

    pub(crate) fn publish_todos(&self, session: &str, todos: &[Todo]) {
        self.publish(session, crate::Event::new("todos").field("todos", &todos));
    }
}

/// Refuses anything it would otherwise have to guess at.
pub(crate) fn parse_todos(raw: &str) -> Result<Vec<Todo>, String> {
    if raw.is_empty() {
        return Err("todo_write: the arguments were empty".into());
    }
    let (args, failure): (TodoArgs, _) = read(raw, true);
    if let Some(failure) = failure {
        if matches!(failure, Failure::Syntax(_)) {
            return Err("todo_write: the arguments are not valid JSON".into());
        }
        return Err(match field_error(raw, &failure) {
            Some(message) => format!("todo_write: {message}"),
            None => {
                format!("todo_write: {failure}: send todos, each item with content and status only")
            }
        });
    }
    let Some(list) = args.todos else {
        return Err(
            "todo_write: todos is missing: send the whole list, or an empty one to clear it".into(),
        );
    };
    if list.len() > MAX_TODOS {
        return Err(format!(
            "todo_write: {} steps, keep the plan under {MAX_TODOS}",
            list.len()
        ));
    }
    let mut out: Vec<Todo> = Vec::with_capacity(list.len());
    for (i, t) in list.into_iter().enumerate() {
        let content = gostd::trim(&t.content).to_owned();
        if content.is_empty() {
            return Err(format!("todo_write: item {} has no content", i + 1));
        }
        if !matches!(t.status.as_str(), PENDING | IN_PROGRESS | COMPLETED) {
            return Err(format!(
                "todo_write: item {} has status {}: use pending, in_progress or completed",
                i + 1,
                gostd::quote(&t.status)
            ));
        }
        if out.iter().any(|o| o.content == content) {
            return Err(format!(
                "todo_write: {} is listed twice: each step appears once",
                gostd::quote(&content)
            ));
        }
        out.push(Todo {
            content,
            status: t.status,
        });
    }
    Ok(out)
}

/// The list reads top to bottom: completed, at most one in progress, then the
/// ones not started.
pub(crate) fn check_order(todos: &[Todo]) -> Result<(), String> {
    let rank = |s: &str| match s {
        COMPLETED => 0,
        IN_PROGRESS => 1,
        _ => 2,
    };
    let mut doing = "";
    for (i, t) in todos.iter().enumerate() {
        if t.status == IN_PROGRESS {
            if !doing.is_empty() {
                return Err(format!(
                    "todo_write: {} and {} are both in_progress: keep one step in progress at a time",
                    gostd::quote(doing),
                    gostd::quote(&t.content)
                ));
            }
            doing = &t.content;
        }
        if i > 0 && rank(&t.status) < rank(&todos[i - 1].status) {
            let before = &todos[i - 1];
            return Err(format!(
                "todo_write: {} is {} but comes after {}, which is {}: list completed steps first, then the one in progress, then the pending ones, moving a step you take out of order to its place",
                gostd::quote(&t.content),
                t.status,
                gostd::quote(&before.content),
                before.status
            ));
        }
    }
    Ok(())
}

pub(crate) fn render_todos(todos: &[Todo]) -> String {
    if todos.is_empty() {
        return "the plan is empty".into();
    }
    let mut out = format!("{}\n", count_todos(todos));
    for t in todos {
        let mark = match t.status.as_str() {
            COMPLETED => "x",
            IN_PROGRESS => ">",
            PENDING => " ",
            _ => "",
        };
        out.push_str(&format!("- [{mark}] {}\n", t.content));
    }
    out
}

pub(crate) fn tally_todos(todos: &[Todo]) -> (usize, usize) {
    let of = |status| todos.iter().filter(|t| t.status == status).count();
    (of(COMPLETED), of(IN_PROGRESS))
}

/// The one line the collapsed row and the tool result share.
fn count_todos(todos: &[Todo]) -> String {
    let (done, doing) = tally_todos(todos);
    let all = todos.len();
    if doing > 0 {
        format!("{done} of {all} done, {doing} in hand")
    } else {
        format!("{done} of {all} done")
    }
}

/// The step to take next: the one in progress, else the first not started.
pub(crate) fn next_todo(todos: &[Todo]) -> &str {
    let with = |status| todos.iter().find(|t| t.status == status);
    with(IN_PROGRESS)
        .or_else(|| with(PENDING))
        .map_or("", |t| t.content.as_str())
}

/// The list an approved plan starts, with its first step in hand.
pub(crate) fn seed_todos(plan: &Plan) -> Vec<Todo> {
    let steps = plan.steps.as_deref().unwrap_or_default();
    let status = |i| if i == 0 { IN_PROGRESS } else { PENDING };
    steps
        .iter()
        .enumerate()
        .map(|(i, step)| Todo {
            content: step.clone(),
            status: status(i).to_owned(),
        })
        .collect()
}

/// The line a tool result carries while the request's own plan has steps left.
pub(crate) fn todo_note(s: &Session, tool: &str, offer: &tools::Offer) -> String {
    if tool == "todo_write" || !offer.in_mode("todo_write") || !offer.in_set("todo_write") {
        return String::new();
    }
    let inner = s.lock();
    if !inner.carries_todos() {
        return String::new();
    }
    prompts::todo_note(next_todo(&inner.doc.todos))
}
