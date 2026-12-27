//! What the server holds that every screen reads, and the little the app owns
//! beside it.

use client::protocol::{PermMode, ServerMode, Toolset};
use client::{
    Agent, Config, McpServer, Model, Project, ProtocolInfo, Routine, SearchConfig, Session,
    SessionFeed, State, ToolDebug, TurnStatus,
};
use std::collections::{BTreeMap, BTreeSet};

pub struct AppData {
    pub ready: bool,
    pub mode: ServerMode,
    pub config: Option<Config>,
    pub search: Option<SearchConfig>,
    pub agents: Vec<Agent>,
    pub projects: Vec<Project>,
    pub models: Vec<Model>,
    pub protocols: Vec<ProtocolInfo>,
    pub sessions: BTreeMap<String, Vec<Session>>,
    pub project_path: String,
    pub allowlist: Vec<String>,
    pub mcp: Vec<McpServer>,
    pub routines: Vec<Routine>,
    pub tool_debug: Option<ToolDebug>,
    /// What every session that is not idle is doing.
    pub states: BTreeMap<String, TurnStatus>,
    /// Background commands still running, by session.
    pub running: BTreeMap<String, i64>,
    /// Sessions whose turn ended while they were not open.
    pub finished: BTreeSet<String>,
    pub sidebar: bool,
    pub agents_open: bool,
    pub mcp_open: bool,
    pub routines_open: bool,
    /// The settings pane on screen, empty while closed.
    pub settings_at: String,
    /// The pane a dialog opened from settings goes back to.
    pub back_to_settings: String,
    pub error: String,
    pub connected: bool,
    pub detect_error: String,
    pub detect_kind: String,
    pub models_error: String,
    pub models_kind: String,
    /// Whether the model server is being asked what it holds.
    pub asking: bool,
}

impl Default for AppData {
    fn default() -> Self {
        AppData {
            ready: false,
            mode: ServerMode::Router,
            config: None,
            search: None,
            agents: Vec::new(),
            projects: Vec::new(),
            models: Vec::new(),
            protocols: Vec::new(),
            sessions: BTreeMap::new(),
            project_path: String::new(),
            allowlist: Vec::new(),
            mcp: Vec::new(),
            routines: Vec::new(),
            tool_debug: None,
            states: BTreeMap::new(),
            running: BTreeMap::new(),
            finished: BTreeSet::new(),
            sidebar: true,
            agents_open: false,
            mcp_open: false,
            routines_open: false,
            settings_at: String::new(),
            back_to_settings: String::new(),
            error: String::new(),
            connected: true,
            detect_error: String::new(),
            detect_kind: String::new(),
            models_error: String::new(),
            models_kind: String::new(),
            asking: false,
        }
    }
}

impl AppData {
    pub fn take_state(&mut self, mut s: State) {
        self.config = Some(s.config.clone());
        self.search = Some(s.search.clone());
        self.agents = std::mem::take(&mut s.agents);
        self.projects = std::mem::take(&mut s.projects);
        self.protocols = std::mem::take(&mut s.protocols);
        self.take_reading(s);
    }

    /// Only what the model server said of itself. The rest of a state that
    /// waited for it may be older than what is on screen.
    pub fn take_reading(&mut self, s: State) {
        self.mode = s.mode;
        self.detect_error = s.detect_error;
        self.detect_kind = s.detect_kind;
        self.models_error = s.models_error;
        self.models_kind = s.models_kind;
        self.models = s.models;
    }

    /// Whether the model server has yet to say anything, good or bad.
    pub fn unheard(&self) -> bool {
        self.asking
            && self.models.is_empty()
            && self.detect_error.is_empty()
            && self.models_error.is_empty()
    }

    /// The feed of every session's state. `open` is the session on screen.
    pub fn take_feed(&mut self, feed: BTreeMap<String, SessionFeed>, whole: bool, open: &str) {
        if whole {
            self.states.clear();
            self.running.clear();
        }
        for (id, item) in feed {
            match item.state {
                Some(TurnStatus::Idle) => {
                    if self.states.remove(&id).is_some() && id != open {
                        self.finished.insert(id.clone());
                    }
                }
                Some(state) => {
                    self.states.insert(id.clone(), state);
                }
                None => {}
            }
            match item.running {
                Some(0) => {
                    self.running.remove(&id);
                }
                Some(n) => {
                    self.running.insert(id, n);
                }
                None => {}
            }
        }
    }

    pub fn sessions_of(&self, path: &str) -> &[Session] {
        self.sessions.get(path).map_or(&[], Vec::as_slice)
    }

    pub fn active_agent(&self) -> Option<&Agent> {
        let id = &self.config.as_ref()?.agent;
        self.agents.iter().find(|a| &a.id == id)
    }

    /// Whether the harness could run a turn now.
    pub fn agent_ready(&self) -> bool {
        let fatal = |k: &str| matches!(k, "unreachable" | "canceled" | "auth");
        self.active_agent().is_some()
            && !fatal(&self.detect_kind)
            && !fatal(&self.models_kind)
            && !self.models.is_empty()
    }

    /// The protocol a new agent starts with.
    pub fn default_protocol(&self) -> String {
        self.protocols
            .iter()
            .find(|p| p.default)
            .or_else(|| self.protocols.first())
            .map(|p| p.name.clone())
            .unwrap_or_default()
    }

    /// The open session's toolset, or the one a new session gets.
    pub fn toolset(&self, session: Option<&Toolset>) -> Toolset {
        session
            .or(self.config.as_ref().map(|c| &c.toolset))
            .cloned()
            .unwrap_or(Toolset::Full)
    }

    pub fn offers_plan(&self, session: Option<&Toolset>, session_tools: &[String]) -> bool {
        match self.toolset(session) {
            Toolset::Custom => {
                let picked = if session.is_some() {
                    session_tools
                } else {
                    self.config.as_ref().map_or(&[][..], |c| &c.tools)
                };
                picked.iter().any(|t| t == client::tools::WRITE_PLAN)
            }
            t => t == Toolset::Full,
        }
    }

    pub fn perm_mode(&self, routine: Option<&PermMode>) -> PermMode {
        routine
            .or(self.config.as_ref().map(|c| &c.permissions))
            .cloned()
            .unwrap_or(PermMode::Ask)
    }
}
