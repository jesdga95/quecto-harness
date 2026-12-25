use crate::file::File;
use crate::mcp::read_mcp;
use crate::{Agent, Config, Error, McpServer, Paths, fail, resolve_mcp, write_atomic};
use gostd::fs::op_error;
use gostd::text::{equal_fold, fields, quote};
use gostd::{Field, path};
use std::collections::{BTreeMap, HashSet};
use std::io;
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Holds the resolved configuration, the allowlist and the MCP servers, and is
/// the only writer of their files. Writes flush to the disk before they answer.
#[derive(Debug)]
pub struct Store {
    paths: Paths,
    state: RwLock<State>,
}

#[derive(Debug)]
pub(crate) struct State {
    cfg: Config,
    /// Command prefixes by project, the longest first.
    allow: BTreeMap<String, Vec<String>>,
    notes: Vec<String>,
    /// mcp.json, sorted by name. The file is written only when the servers are
    /// changed, so a first run does not create it.
    pub(crate) mcp: Vec<McpServer>,
    pub(crate) mcp_notes: Vec<String>,
}

/// The value as a file holds it: indented, with a newline at the end.
pub(crate) fn pretty<T: serde::Serialize>(v: &T) -> Result<String, Error> {
    match gojson::to_string_pretty(v) {
        Ok(text) => Ok(text + "\n"),
        Err(e) => fail(e.to_string()),
    }
}

/// Reads a file, or its default when there is none.
fn read_file<T: Field + Default>(path: &str, fix: &str) -> Result<T, Error> {
    match std::fs::read(path) {
        Ok(raw) => gostd::from_slice(&raw).or_else(|e| {
            fail(format!(
                "Read {path}: {e}: fix the JSON or delete the file to start {fix}"
            ))
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => fail(format!("Read {path}: {}", op_error("open", path, &e))),
    }
}

impl Store {
    /// Reads the files, defaulting whatever is absent and writing the result
    /// back, so a first run leaves complete files on disk.
    pub fn open(paths: Paths) -> Result<Store, Error> {
        let file: File = read_file(&paths.config, "from defaults")?;
        let (cfg, notes) = file.resolve(&Config::default());
        let mut allow: BTreeMap<String, Vec<String>> =
            read_file(&paths.allowlist, "with no rules")?;
        for prefixes in allow.values_mut() {
            normalise_prefixes(prefixes);
        }
        let (mcp, mcp_notes) = resolve_mcp(&read_mcp(&paths.mcp)?);
        let store = Store {
            paths,
            state: RwLock::new(State {
                cfg,
                allow,
                notes,
                mcp,
                mcp_notes,
            }),
        };
        {
            let state = store.read();
            store.write_config(&state.cfg)?;
            store.persist_allow(&state.allow)?;
        }
        Ok(store)
    }

    pub(crate) fn read(&self) -> RwLockReadGuard<'_, State> {
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn write(&self) -> RwLockWriteGuard<'_, State> {
        self.state.write().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    pub fn config(&self) -> Config {
        self.read().cfg.clone()
    }

    /// What was wrong with the files, a line each.
    pub fn notes(&self) -> Vec<String> {
        let state = self.read();
        state
            .notes
            .iter()
            .chain(&state.mcp_notes)
            .cloned()
            .collect()
    }

    /// Changes a copy, checks it and writes it. The copy replaces the
    /// configuration only once it is on disk.
    pub fn update(&self, change: impl FnOnce(&mut Config)) -> Result<Config, Error> {
        let mut state = self.write();
        let mut next = state.cfg.clone();
        change(&mut next);
        let (resolved, notes) = next.file().resolve(&Config::default());
        self.write_config(&resolved)?;
        (state.cfg, state.notes) = (resolved, notes);
        Ok(state.cfg.clone())
    }

    fn write_config(&self, c: &Config) -> Result<(), Error> {
        write_atomic(&self.paths.config, pretty(&c.file())?.as_bytes(), 0o600)
    }

    fn persist_allow(&self, allow: &BTreeMap<String, Vec<String>>) -> Result<(), Error> {
        let kept: BTreeMap<_, _> = allow.iter().filter(|(_, v)| !v.is_empty()).collect();
        write_atomic(&self.paths.allowlist, pretty(&kept)?.as_bytes(), 0o600)
    }

    pub fn allowlist(&self, project: &str) -> Vec<String> {
        self.read().allow.get(project).cloned().unwrap_or_default()
    }

    /// The most specific stored prefix that covers a command. A prefix matches
    /// only at a word boundary, so "git status" never covers "git statusfoo".
    pub fn allow_match(&self, project: &str, command: &str) -> Option<String> {
        let command = normalise_command(command);
        let state = self.read();
        let covers = |p: &&String| {
            command
                .strip_prefix(p.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
        };
        state.allow.get(project)?.iter().find(covers).cloned()
    }

    pub fn add_allow(&self, project: &str, prefix: &str) -> Result<(), Error> {
        let prefix = normalise_command(prefix);
        if prefix.is_empty() {
            return fail("The rule is empty: type the command prefix to allow");
        }
        let mut state = self.write();
        let rules = state.allow.entry(project.to_owned()).or_default();
        if rules.contains(&prefix) {
            return Ok(());
        }
        rules.push(prefix);
        normalise_prefixes(rules);
        self.persist_allow(&state.allow)
    }

    pub fn remove_allow(&self, project: &str, prefix: &str) -> Result<(), Error> {
        let prefix = normalise_command(prefix);
        let mut state = self.write();
        if let Some(rules) = state.allow.get_mut(project) {
            rules.retain(|p| *p != prefix);
        }
        self.persist_allow(&state.allow)
    }

    /// Stores a folder's resolved path, which is what the path guard compares
    /// against and what keys the allowlist. The newest project is first.
    pub fn add_project(&self, path: &str) -> Result<Config, Error> {
        let real = resolve_project(path)?;
        if self.has_project(&real) {
            return fail(format!("{real} is already in the project list"));
        }
        self.update(|c| c.projects.insert(0, real))
    }

    pub fn remove_project(&self, path: &str) -> Result<Config, Error> {
        let clean = path::clean(path);
        let real = resolve_project(path).unwrap_or_else(|_| clean.clone());
        self.update(|c| c.projects.retain(|p| *p != real && *p != clean))
    }

    /// Sets the order of the project list. The paths must name every project
    /// once, so a list read before an add or remove cannot drop one.
    pub fn reorder_projects(&self, paths: &[String]) -> Result<Config, Error> {
        let sorted = |list: &[String]| {
            let mut list = list.to_vec();
            list.sort_unstable();
            list
        };
        if sorted(paths) != sorted(&self.read().cfg.projects) {
            return fail(
                "The order does not name every project exactly once: refetch the list and try again",
            );
        }
        self.update(|c| c.projects = paths.to_vec())
    }

    /// Whether a path is one of the configured project roots.
    pub fn has_project(&self, path: &str) -> bool {
        self.read().cfg.projects.iter().any(|p| p == path)
    }

    /// Stores a new agent under a new id. It becomes the active one when
    /// nothing was selected.
    pub fn add_agent(&self, mut agent: Agent) -> Result<(Config, Agent), Error> {
        agent.name = self.free_name(&agent.name, "")?;
        agent.id = crate::new_agent_id();
        let id = agent.id.clone();
        let cfg = self.update(|c| c.agents.push(agent))?;
        with_agent(cfg, &id)
    }

    /// Changes one agent. The name is checked after the change, so a rename is
    /// refused before anything is written.
    pub fn update_agent(
        &self,
        id: &str,
        change: impl FnOnce(&mut Agent),
    ) -> Result<(Config, Agent), Error> {
        let mut next = self
            .read()
            .cfg
            .agent_by_id(id)
            .cloned()
            .ok_or(Error::NoSuchAgent)?;
        change(&mut next);
        next.name = self.free_name(&next.name, id)?;
        let cfg = self.update(|c| {
            if let Some(a) = c.agents.iter_mut().find(|a| a.id == id) {
                *a = next;
            }
        })?;
        with_agent(cfg, id)
    }

    /// Drops an agent. Removing the active one hands the turn to the first
    /// agent left that is enabled.
    pub fn remove_agent(&self, id: &str) -> Result<Config, Error> {
        if self.read().cfg.agent_by_id(id).is_none() {
            return Err(Error::NoSuchAgent);
        }
        self.update(|c| {
            c.agents.retain(|a| a.id != id);
            for a in &mut c.agents {
                a.calls.retain(|call| call != id);
            }
            if c.agent_id == id {
                c.select_first_enabled();
            }
        })
    }

    /// Points the harness at one agent. A half-configured one may be selected:
    /// what it is missing is reported when a message is sent.
    pub fn select_agent(&self, id: &str) -> Result<Config, Error> {
        let agent = self
            .read()
            .cfg
            .agent_by_id(id)
            .cloned()
            .ok_or(Error::NoSuchAgent)?;
        if !agent.enabled {
            return fail(format!(
                "Agent {} is disabled: enable it to select it",
                quote(&agent.name)
            ));
        }
        self.update(|c| c.agent_id = agent.id)
    }

    /// The identity of every agent's model client, for the pool to keep.
    pub fn agent_keys(&self) -> Vec<String> {
        let state = self.read();
        state
            .cfg
            .agents
            .iter()
            .map(|a| llm::key(&a.url, &a.key, &a.protocol))
            .collect()
    }

    /// The name trimmed, unless it is blank or another agent has it. The id is
    /// the identity; this is for the reader, who picks an agent by its name.
    fn free_name(&self, name: &str, own: &str) -> Result<String, Error> {
        let name = name.trim();
        if name.is_empty() {
            return fail("Name the agent: an agent needs a name");
        }
        let state = self.read();
        if let Some(a) = state
            .cfg
            .agents
            .iter()
            .find(|a| a.id != own && equal_fold(&a.name, name))
        {
            return fail(format!(
                "An agent named {} already exists: choose another name",
                quote(&a.name)
            ));
        }
        Ok(name.to_owned())
    }
}

fn with_agent(cfg: Config, id: &str) -> Result<(Config, Agent), Error> {
    let agent = cfg.agent_by_id(id).cloned().ok_or(Error::NoSuchAgent)?;
    Ok((cfg, agent))
}

/// Runs of white space collapsed, so a stored prefix and a command compare the
/// same way.
pub fn normalise_command(s: &str) -> String {
    fields(s)
}

/// Drops empties and repeats and sorts the longest first, so the first match
/// is the most specific.
fn normalise_prefixes(list: &mut Vec<String>) {
    let mut seen = HashSet::new();
    *list = list
        .iter()
        .map(|p| normalise_command(p))
        .filter(|p| !p.is_empty() && seen.insert(p.clone()))
        .collect();
    list.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
}

/// The form of a folder's path used as the path guard root and the allowlist
/// key: absolute, with links followed.
pub fn resolve_project(path: &str) -> Result<String, Error> {
    if path.trim().is_empty() {
        return fail("The path is empty: choose a folder");
    }
    let abs = match path::abs(path) {
        Ok(abs) => abs,
        Err(e) => return fail(format!("Resolve {path}: {}", gostd::errno(&e))),
    };
    let found = path::eval_symlinks(&abs).and_then(|real| Ok((std::fs::metadata(&real)?, real)));
    let Ok((info, real)) = found else {
        return fail(format!("Open {abs}: no such folder, or it cannot be read"));
    };
    if !info.is_dir() {
        return fail(format!("{abs} is a file: choose a folder"));
    }
    if std::fs::File::open(&real).is_err() {
        return fail(format!("Read {real}: check the permissions on the folder"));
    }
    Ok(real)
}
