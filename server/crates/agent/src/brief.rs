//! What a turn's prompt and request need beyond the agent and the project.

use crate::Engine;
use crate::session::Session;
use config::{Agent, Config, WorkMode};
use prompts::AgentBrief;
use std::path::Path;
use store::Entry;
use tokio_util::sync::CancellationToken;

/// The project's own rules, read once per turn into the system prompt.
const RULES_FILE: &str = "AGENTS.md";

#[derive(Debug, Clone, Default)]
pub(crate) struct Brief {
    pub offer: tools::Offer,
    pub agents: Vec<AgentBrief>,
    /// The session that gave this one its task.
    pub launcher: String,
    /// The agent the turn runs on, as the offer read it.
    pub caller: Agent,
    /// What a call that does not say whether it waits does.
    pub subagent_wait: bool,
    /// The content of the rules file and its name as it stands on disk.
    pub rules: String,
    pub rules_name: String,
}

impl Brief {
    /// How many agents a plan may use at once.
    pub fn slots(&self) -> i64 {
        1 + self.agents.iter().map(|a| a.slots).sum::<i64>()
    }

    /// What the first message sent in a mode carries in front of it.
    pub fn mode_rules(&self, mode: &WorkMode) -> String {
        if *mode == WorkMode::Plan {
            return prompts::mode_plan(prompts::PlanMode {
                can_ask: self.offer.ask,
                question: self.offer.sends("ask_user_question"),
                can_search: self.offer.sends("web_search"),
                slots: self.slots(),
            });
        }
        prompts::mode_execute().into()
    }
}

/// The rules file in a project root, exact case first and then any casing.
fn find_rules_file(project: &str) -> String {
    let Ok(entries) = std::fs::read_dir(project) else {
        return String::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|d| d.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|d| d.file_name().into_string().ok())
        .collect();
    names.sort_unstable();
    if names.iter().any(|n| n == RULES_FILE) {
        return RULES_FILE.into();
    }
    let folded = names
        .into_iter()
        .find(|n| n.eq_ignore_ascii_case(RULES_FILE));
    folded.unwrap_or_default()
}

/// The content, the name and a note saying why the rules are not in the prompt.
pub(crate) fn read_rules(project: &str) -> (String, String, String) {
    let none = Default::default;
    let name = find_rules_file(project);
    if name.is_empty() {
        return (none(), none(), none());
    }
    let path = Path::new(project).join(&name);
    let size = match std::fs::metadata(&path) {
        Ok(info) if info.len() > 0 => info.len(),
        _ => return (none(), none(), none()),
    };
    let limit = tools::MAX_ATTACHMENT;
    if size > limit {
        let note = format!(
            "{name} is {} kb, the limit is {} kb: it is not in the prompt",
            size / 1024,
            limit / 1024
        );
        return (none(), name, note);
    }
    match std::fs::read(&path) {
        Ok(raw) => (gostd::lossy(&raw).into_owned(), name, none()),
        Err(_) => {
            let note = format!("{name} could not be read: check the permissions on the file");
            (none(), name, note)
        }
    }
}

/// What the delegation list says an agent is for.
pub(crate) fn role(a: &Agent) -> String {
    let text = if a.description.is_empty() {
        &a.instructions
    } else {
        &a.description
    };
    let line = gostd::trim(text).split('\n').next().unwrap_or_default();
    gostd::trim(line).to_owned()
}

/// The agents the caller may hand work to and how many runs each takes at
/// once. An agent with no room left is not listed.
pub(crate) fn hand_off(cfg: &Config, me: &Agent) -> Vec<AgentBrief> {
    let callable = cfg
        .agents
        .iter()
        .filter(|a| a.enabled && me.calls.contains(&a.id));
    callable
        .filter_map(|a| {
            let free = a.concurrency - i64::from(a.id == me.id);
            (free >= 1).then(|| AgentBrief {
                name: a.name.clone(),
                role: role(a),
                slots: free,
            })
        })
        .collect()
}

/// The agent an id names, or an empty one that calls nobody.
pub(crate) fn agent_or_none(cfg: &Config, id: &str) -> Agent {
    cfg.agent_by_id(id).cloned().unwrap_or_default()
}

impl Engine {
    /// What a session may do this turn. A subagent hands work to nobody and
    /// asks nobody.
    pub(crate) fn brief_for(&self, cancel: &CancellationToken, s: &Session, cfg: &Config) -> Brief {
        let (mine, mode, project, set, custom, routine) = {
            let inner = s.lock();
            let d = &inner.doc;
            (
                d.agent.clone(),
                inner.mode(),
                d.project.clone(),
                d.toolset.clone(),
                d.tools.clone(),
                !d.routine_mode.as_str().is_empty(),
            )
        };
        let (rules, rules_name, note) = read_rules(&project);
        self.show_note(s, note, |inner| &mut inner.rules_note);
        let mcp = self.mcp_tools(cancel, s, &project, &set);
        let mut b = Brief {
            rules,
            rules_name,
            subagent_wait: cfg.subagent_wait,
            offer: tools::Offer {
                set,
                custom,
                mode,
                message: true,
                search: cfg.search.enabled(),
                mcp,
                ..tools::Offer::default()
            },
            ..Brief::default()
        };
        if !s.parent.is_empty() {
            b.launcher.clone_from(&s.parent);
            return b;
        }
        b.offer.ask = true;
        // A routine's own run does not schedule more.
        b.offer.schedule = !routine;
        b.caller = agent_or_none(cfg, &mine);
        b.agents = hand_off(cfg, &b.caller);
        b.offer.agents = !b.agents.is_empty();
        b
    }

    /// How many agents a plan may use at once.
    pub(crate) fn plan_slots(&self, s: &Session) -> i64 {
        let mine = s.lock().doc.agent.clone();
        let cfg = self.cfg.config();
        let me = agent_or_none(&cfg, &mine);
        1 + hand_off(&cfg, &me).iter().map(|a| a.slots).sum::<i64>()
    }

    /// What the MCP servers offer a turn in `project`. A server left out is
    /// said once in the transcript.
    fn mcp_tools(
        &self,
        cancel: &CancellationToken,
        s: &Session,
        project: &str,
        set: &config::Toolset,
    ) -> Vec<mcp_types::Offered> {
        let Some(mcp) = self.mcp.get() else {
            return Vec::new();
        };
        if !tools::in_set(set, &[], mcp_types::WIRE_PREFIX) {
            return Vec::new();
        }
        let (offered, notes) = self.handle.block_on(mcp.tools(cancel, project));
        self.show_note(s, notes.join("\n"), |inner| &mut inner.mcp_note);
        offered
    }

    /// Writes a warning into the transcript, once while it stays the same.
    fn show_note(
        &self,
        s: &Session,
        note: String,
        held: fn(&mut crate::session::Inner) -> &mut String,
    ) {
        {
            let mut inner = s.lock();
            let last = held(&mut inner);
            if *last == note {
                return;
            }
            last.clone_from(&note);
            if note.is_empty() {
                return;
            }
            inner.append(status(note.clone()));
        }
        self.save(s);
        self.publish_status(&s.id, &note);
    }
}

/// The line an error leaves, so that it is still there when the session is read again.
pub(crate) fn failure(kind: &str, message: &str) -> Entry {
    let mut entry = status(message.into());
    entry.meta.insert("error".into(), kind.into());
    entry
}

/// A line of the transcript that is never sent.
pub(crate) fn status(content: String) -> Entry {
    Entry {
        kind: "status".into(),
        content,
        visible: true,
        ..Entry::default()
    }
}
