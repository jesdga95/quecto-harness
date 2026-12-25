//! One tool call: what the policy reads of it, the card it may need, running
//! it and the entry that pairs it with its result.

use crate::brief::Brief;
use crate::routine::{proposal, scheduled};
use crate::session::{Meta, Session, join_messages, meta};
use crate::{Engine, Event, TurnState};
use config::{Agent, Config, Mode};
use llm::ToolCall;
use perms::{Decision, DecisionKind};
use serde_json::{Value, json};
use std::sync::Arc;
use store::{Attachment, Entry, PermissionRecord};
use tokio_util::sync::CancellationToken;

/// The tools whose call may have changed something outside the session by the
/// time a crash cut it off. Every MCP tool counts as one too.
const SIDE_EFFECTS: [&str; 5] = ["bash", "write", "edit", "subagent", "send_message"];

/// The tools that read and change nothing.
const READ_TOOLS: [&str; 4] = ["read", "read_image", "grep", "web_search"];

/// What one call produced, before it is appended.
#[derive(Default)]
pub(crate) struct Produced {
    pub content: String,
    pub exit_code: Option<i64>,
    pub truncated: bool,
    pub meta: Meta,
    /// The pictures the result carries, already in the file store.
    pub images: Vec<Attachment>,
}

impl Produced {
    pub fn failed(message: String) -> Produced {
        Produced {
            content: message,
            meta: meta([("error", Value::Bool(true))]),
            ..Produced::default()
        }
    }
}

/// Whether a tool only reads: a built-in one on the list, or an MCP tool whose
/// server the user marked read only.
pub(crate) fn reads_only(offer: &tools::Offer, name: &str) -> bool {
    offer
        .mcp_tool(name)
        .map_or_else(|| READ_TOOLS.contains(&name), |t| t.read_only)
}

/// Whether this turn's request left a tool out. `subagent` is left to its own
/// tool, which says why no agent can take the work.
pub(crate) fn withheld(offer: &tools::Offer, name: &str) -> bool {
    !offer.in_set(name) || (name != "subagent" && !offer.sends(name))
}

/// The fields the policy reads, decoded with the tool's own argument type.
pub(crate) fn permission_record(call: &ToolCall) -> Result<PermissionRecord, String> {
    use tools::args::decode;
    let name = call.function.name.as_str();
    let raw = call.function.arguments.as_str();
    let mut r = PermissionRecord {
        tool: name.to_owned(),
        ..PermissionRecord::default()
    };
    match name {
        "read" => r.path = decode::<tools::ReadFileArgs>(name, raw)?.path,
        "read_image" => r.path = decode::<tools::ReadImageArgs>(name, raw)?.path,
        "grep" => r.path = decode::<tools::FindArgs>(name, raw)?.path,
        "write" => r.path = decode::<tools::WriteFileArgs>(name, raw)?.path,
        "edit" => r.path = decode::<tools::ReplaceInFileArgs>(name, raw)?.path,
        "bash" => r.command = decode::<tools::RunShellArgs>(name, raw)?.command,
        "web_search" => r.command = decode::<tools::WebSearchArgs>(name, raw)?.query,
        "remember" => {
            let args: tools::RememberArgs = decode(name, raw)?;
            r.command = if args.forget {
                format!("Forget: {}", args.note)
            } else {
                args.note
            };
        }
        "schedule" => r.command = proposal(&scheduled(&decode(name, raw)?)?),
        _ if mcp_types::is_wire(name) => r.command = raw.to_owned(),
        _ => {}
    }
    Ok(r)
}

fn tool_output(index: usize, call: &ToolCall, entry: &Entry) -> Event {
    let meta = (!entry.meta.is_empty()).then_some(&entry.meta);
    Event::new("tool_output")
        .field("index", &index)
        .field("id", &call.id)
        .field("name", &call.function.name)
        .field("output", &entry.content)
        .field("exit_code", &entry.exit_code)
        .field("truncated", &entry.truncated)
        .field("meta", &meta)
}

impl Engine {
    pub(crate) fn publish_output(&self, s: &Session, index: usize, call: &ToolCall, entry: &Entry) {
        self.publish(&s.id, tool_output(index, call, entry));
    }

    /// Whether the policy lets a call run without a card, noting which mode
    /// did.
    pub(crate) fn auto_allow(
        &self,
        project: &str,
        runner: &tools::Runner,
        mode: &Mode,
        r: &mut PermissionRecord,
    ) -> bool {
        let outside = runner.outside(&r.path);
        let action = self
            .broker
            .evaluate(project, &r.tool, &r.command, &r.path, outside, mode);
        if action != perms::Action::Allow {
            return false;
        }
        r.decision = if *mode == Mode::Full { "full" } else { "auto" }.to_owned();
        true
    }

    /// Applies the policy and waits on the card where one is needed. None says
    /// the session was stopped under the card.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn decide(
        &self,
        cancel: &CancellationToken,
        s: &Session,
        cfg: &Config,
        a: &Agent,
        runner: &tools::Runner,
        call: &ToolCall,
        record: &mut PermissionRecord,
    ) -> Option<Decision> {
        let project = s.lock().doc.project.clone();
        if self.auto_allow(&project, runner, &cfg.mode, record) {
            return Some(Decision::once());
        }
        // The id is minted here, so the record kept with the entry carries the
        // one the card was asked with.
        let mut req = perms::Request {
            id: perms::new_request_id(),
            session: s.id.clone(),
            project,
            tool: record.tool.clone(),
            command: record.command.clone(),
            path: record.path.clone(),
            prefix: perms::default_prefix(&record.command),
            args: call.function.arguments.clone(),
            ..perms::Request::default()
        };
        if record.tool == "bash" {
            let (args, failure): (tools::RunShellArgs, _) =
                tools::args::read(&call.function.arguments, false);
            if failure.is_none() {
                req.description = gostd::trim(&args.description).to_owned();
            }
        }
        if let Some(t) = runner.mcp_tools.get(&record.tool) {
            req.server.clone_from(&t.server);
            req.mcp_tool.clone_from(&t.tool);
            req.prefix.clear();
        }
        // A subagent's card belongs in the conversation the person has open.
        if !s.parent.is_empty() {
            req.route.clone_from(&s.parent);
            req.agent.clone_from(&a.name);
        }
        record.id.clone_from(&req.id);
        self.set_state(s, TurnState::Deciding);
        let asked = self.handle.block_on(self.broker.ask(cancel, req));
        let Ok(decision) = asked else {
            record.decision = "stopped".into();
            self.publish_decided(s, record);
            return None;
        };
        record.decision = decision.kind.as_str().to_owned();
        record.prefix.clone_from(&decision.prefix);
        record.reason.clone_from(&decision.reason);
        self.publish_decided(s, record);
        if !decision.note.is_empty() {
            self.publish_error(&s.id, "allowlist", &decision.note);
        }
        Some(decision)
    }

    /// Closes a card that is open in the app, which a stop answers for
    /// every tab.
    fn publish_decided(&self, s: &Session, r: &PermissionRecord) {
        if r.id.is_empty() {
            return;
        }
        let event = Event::new("permission_done")
            .field("id", &r.id)
            .field("decision", &r.decision)
            .field("prefix", &r.prefix)
            .field("reason", &r.reason);
        self.publish(&s.id, event);
    }

    /// Marks the moment a call begins. A shell call carries the deadline it was
    /// given.
    pub(crate) fn publish_started(
        &self,
        s: &Session,
        runner: &tools::Runner,
        call: &ToolCall,
        index: usize,
    ) {
        let mut event = Event::new("tool_start")
            .field("index", &index)
            .field("id", &call.id)
            .field("name", &call.function.name);
        if call.function.name == "bash" {
            let raw = &call.function.arguments;
            event = if runner.shell_background(raw) {
                event.field("background", &true)
            } else {
                event.field("timeout_s", &runner.shell_timeout(raw).as_secs())
            };
        }
        self.publish(&s.id, event);
    }

    /// Records on the assistant entry that a call with side effects is about to
    /// run, and saves it first, so a harness that stops before the result lands
    /// knows the call may have done its work.
    pub(crate) fn mark_started(&self, s: &Session, call: &ToolCall) {
        let name = call.function.name.as_str();
        if !SIDE_EFFECTS.contains(&name) && !mcp_types::is_wire(name) {
            return;
        }
        {
            let mut inner = s.lock();
            let entries = inner.doc.entries.iter_mut().rev();
            if let Some(e) = entries.into_iter().find(|e| e.kind == "assistant") {
                let started = e.meta.entry("started".into()).or_insert_with(|| json!([]));
                match started.as_array_mut() {
                    Some(list) => list.push(json!(call.id)),
                    None => *started = json!([call.id]),
                }
            }
        }
        self.save(s);
    }

    /// Runs one call, or writes its denial.
    pub(crate) fn run_tool(
        &self,
        cancel: &CancellationToken,
        s: &Arc<Session>,
        runner: &tools::Runner,
        call: &ToolCall,
        decision: &Decision,
    ) -> Produced {
        if decision.kind == DecisionKind::Deny {
            return Produced {
                content: perms::denial_content(&decision.reason),
                ..Produced::default()
            };
        }
        let raw = call.function.arguments.as_str();
        let result = match call.function.name.as_str() {
            "read" => runner.read_file(raw),
            "read_image" => runner.read_image(raw),
            "grep" => runner.find(cancel, raw),
            "web_search" => self.handle.block_on(runner.web_search(cancel, raw)),
            "write" => runner.write_file(raw),
            "edit" => runner.replace_in_file(raw),
            "bash" => self.run_bash(cancel, s, runner, call),
            "processes" => Ok(self.list_processes(s)),
            "remember" => self.remember(raw),
            "schedule" => tools::args::decode("schedule", raw)
                .and_then(|a| scheduled(&a))
                .and_then(|r| self.create_routine(s, r))
                .map(|out| crate::ask::said(&out)),
            "todo_write" => self.write_todos(s, raw),
            "ask_user_question" => self.ask_question(cancel, s, call),
            "subagent" => self.run_agent(cancel, s, call),
            "send_message" => self.send_to_agent(s, call),
            "write_plan" => self.write_plan(s, raw),
            "exit_plan_mode" => self.submit_plan(cancel, s, call),
            name if mcp_types::is_wire(name) => {
                self.handle.block_on(runner.call_mcp(cancel, name, raw))
            }
            name => Err(prompts::no_such_tool(name)),
        };
        // The flag lets the row say the call failed, since only bash has an
        // exit code to say it with.
        let result = match result {
            Ok(result) => result,
            Err(message) => return Produced::failed(message),
        };
        let mut out = Produced {
            content: result.output,
            exit_code: result.exit_code.map(i64::from),
            truncated: result.truncated,
            meta: result.meta.unwrap_or_default(),
            images: Vec::new(),
        };
        for image in result.image.iter().chain(&result.images) {
            self.keep_image(&mut out, image);
        }
        out
    }

    fn remember(&self, raw: &str) -> Result<tools::Outcome, String> {
        let args: tools::RememberArgs = tools::args::decode("remember", raw)?;
        if args.forget {
            self.cfg.forget(&args.note).map_err(|e| e.to_string())?;
            // This conversation still lists the note in its prompt, which is
            // left as it is.
            return Ok(crate::ask::said(prompts::note_removed()));
        }
        self.cfg.remember(&args.note).map_err(|e| e.to_string())?;
        Ok(crate::ask::said(prompts::note_saved()))
    }

    /// Copies a result's picture into the file store, so every later request
    /// sends the bytes that were read.
    fn keep_image(&self, out: &mut Produced, image: &tools::Image) {
        let stored = if image.data.is_empty() {
            self.files.put(&image.abs)
        } else {
            self.files.put_bytes(&image.data)
        };
        let (id, size) = match stored {
            Ok(stored) => stored,
            Err(e) => {
                out.content = format!("{} could not be kept for the model: {e}", image.path);
                out.meta = meta([("error", Value::Bool(true))]);
                return;
            }
        };
        out.meta.entry("image".into()).or_insert_with(|| json!(id));
        let ids = out.meta.entry("images".into()).or_insert_with(|| json!([]));
        match ids.as_array_mut() {
            Some(list) => list.push(json!(id)),
            None => *ids = json!([id]),
        }
        out.images.push(Attachment {
            path: image.path.clone(),
            kind: "image".into(),
            mime: image.mime.clone(),
            bytes: size,
            file: id,
            ..Attachment::default()
        });
    }

    /// Appends the tool entry that pairs a call with its result. A note goes
    /// after the output, and the plan's step is kept beside it.
    pub(crate) fn append_tool(
        &self,
        s: &Session,
        call: &ToolCall,
        record: Option<PermissionRecord>,
        out: Produced,
        note: &str,
        offer: Option<&tools::Offer>,
    ) -> Entry {
        let content = if note.is_empty() {
            out.content
        } else {
            join_messages(&out.content, &format!("\n{note}"))
        };
        let entry = Entry {
            kind: "tool".into(),
            role: "tool".into(),
            tool_call_id: call.id.clone(),
            tool_name: call.function.name.clone(),
            content,
            exit_code: out.exit_code,
            truncated: out.truncated,
            permission: record,
            meta: out.meta,
            attachments: out.images,
            in_context: true,
            visible: true,
            ..Entry::default()
        };
        let at = s.lock().append(entry);
        let todo = offer.map_or_else(String::new, |offer| {
            crate::todos::todo_note(s, &call.function.name, offer)
        });
        let mut inner = s.lock();
        inner.doc.entries[at].todo_note = todo;
        inner.doc.entries[at].clone()
    }

    /// Answers a call that was not run with a sentence for the model.
    pub(crate) fn answer_call(&self, s: &Session, call: &ToolCall, content: String) -> Entry {
        let out = Produced {
            content,
            ..Produced::default()
        };
        self.append_tool(s, call, None, out, "", None)
    }

    /// Answers every call of a reply made after the budget was spent, so each
    /// keeps its pair.
    pub(crate) fn refuse_calls(&self, s: &Session, calls: &[ToolCall]) {
        for (index, call) in calls.iter().enumerate() {
            let entry = self.answer_call(s, call, prompts::budget_spent().to_owned());
            let event = Event::new("tool_output")
                .field("index", &index)
                .field("id", &call.id)
                .field("name", &call.function.name)
                .field("output", &entry.content)
                .field("exit_code", &None::<i64>)
                .field("truncated", &false);
            self.publish(&s.id, event);
        }
        self.save(s);
    }

    /// The calls a reply makes that the turn does not send or cannot decode,
    /// answered where they stand. None lets the call run.
    pub(crate) fn reject(
        &self,
        s: &Session,
        cfg: &Config,
        brief: &Brief,
        call: &ToolCall,
        record: &Result<PermissionRecord, String>,
    ) -> Option<Entry> {
        let offer = &brief.offer;
        let name = call.function.name.as_str();
        if offer.knows(name) && (!offer.in_mode(name) || withheld(offer, name)) {
            return Some(self.unavailable(s, call, offer));
        }
        let message = match record {
            Err(e) => e.clone(),
            Ok(_) => brief.refuse(cfg, call)?,
        };
        Some(self.append_tool(s, call, None, Produced::failed(message), "", None))
    }
}
