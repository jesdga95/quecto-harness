//! Every endpoint. The client remembers between calls the project list,
//! session summaries, and where each stream stopped.

use crate::map::{self, OpenCalls};
use crate::model::*;
use crate::transport::{Request, Response, Transport};
use crate::{ApiError, FeedStream, SessionStream};
use protocol as p;
use protocol::{Effort, PermMode, WorkMode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Default)]
pub(crate) struct Recall {
    pub projects: Vec<String>,
    pub summaries: HashMap<String, Session>,
    pub seqs: HashMap<String, i64>,
    pub replies: HashMap<String, OpenCalls>,
}

#[derive(Clone)]
pub struct Client {
    pub(crate) transport: Arc<dyn Transport>,
    recall: Arc<Mutex<Recall>>,
}

type Result<T> = std::result::Result<T, ApiError>;

/// encodeURIComponent.
fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Client {
    pub fn new(transport: Arc<dyn Transport>) -> Client {
        Client {
            transport,
            recall: Arc::default(),
        }
    }

    pub(crate) fn recall(&self) -> MutexGuard<'_, Recall> {
        self.recall.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn raw(
        &self,
        method: &'static str,
        path: String,
        body: Option<Vec<u8>>,
    ) -> Result<Response> {
        let response = self
            .transport
            .request(Request { method, path, body })
            .await?;
        if !(200..300).contains(&response.status) {
            return Err(ApiError::from_response(response.status, &response.body));
        }
        Ok(response)
    }

    async fn call<T: DeserializeOwned + Default>(
        &self,
        method: &'static str,
        path: String,
        body: Option<Vec<u8>>,
    ) -> Result<T> {
        let response = self.raw(method, path, body).await?;
        if response.body.is_empty() {
            return Ok(T::default());
        }
        serde_json::from_slice(&response.body).map_err(|_| {
            ApiError::new(response.status, "The harness sent a reply that is not JSON")
        })
    }

    async fn get<T: DeserializeOwned + Default>(&self, path: impl Into<String>) -> Result<T> {
        self.call("GET", path.into(), None).await
    }

    async fn send<T: DeserializeOwned + Default>(
        &self,
        method: &'static str,
        path: impl Into<String>,
        body: &impl Serialize,
    ) -> Result<T> {
        let body = serde_json::to_vec(body)
            .map_err(|e| ApiError::new(0, format!("Encode the request: {e}")))?;
        self.call(method, path.into(), Some(body)).await
    }

    async fn empty<T: DeserializeOwned + Default>(
        &self,
        method: &'static str,
        path: impl Into<String>,
    ) -> Result<T> {
        self.call(method, path.into(), None).await
    }

    async fn post_empty_body<T: DeserializeOwned + Default>(
        &self,
        path: impl Into<String>,
    ) -> Result<T> {
        self.send("POST", path, &serde_json::Map::new()).await
    }

    /// The state with what is already known of the model server.
    pub async fn get_held_state(&self) -> Result<State> {
        self.state_at("/api/state?held=1").await
    }

    /// The state once the model server has answered or been given up on, which
    /// can take fifteen seconds.
    pub async fn get_state(&self) -> Result<State> {
        self.state_at("/api/state").await
    }

    async fn state_at(&self, path: &str) -> Result<State> {
        let wire: p::State = self.get(path).await?;
        self.recall().projects.clone_from(&wire.projects);
        Ok(map::state(wire))
    }

    pub async fn list_models(&self, refresh: bool) -> Result<Vec<Model>> {
        let path = if refresh {
            "/api/models?refresh=1"
        } else {
            "/api/models"
        };
        let wire: p::ModelList = self.get(path).await?;
        Ok(wire.models.into_iter().map(map::model).collect())
    }

    /// What one model of the active agent reports about itself.
    pub async fn model_props(&self, id: &str) -> Result<ModelProps> {
        self.get(format!("/api/models/props?id={}", enc(id))).await
    }

    /// The host's folder dialog, None when it is dismissed.
    pub async fn pick_directory(&self) -> Result<Option<String>> {
        let wire: p::PickedFolder = self.post_empty_body("/api/fs/pick").await?;
        Ok(wire.path)
    }

    pub async fn pick_files(&self) -> Result<Vec<String>> {
        let wire: p::PickedFiles = self
            .send(
                "POST",
                "/api/fs/pick",
                &p::Pick {
                    kind: Some("file".into()),
                },
            )
            .await?;
        Ok(wire.paths)
    }

    /// Stores pasted bytes, given as base64, and answers their path.
    pub async fn paste_file(&self, name: &str, data: String) -> Result<String> {
        let wire: p::PasteReply = self
            .send(
                "POST",
                "/api/fs/paste",
                &p::Paste {
                    name: name.into(),
                    data,
                },
            )
            .await?;
        Ok(wire.path)
    }

    /// A file chosen in the file dialog, for a preview.
    pub async fn picked_bytes(&self, path: &str) -> Result<Response> {
        self.raw("GET", format!("/api/fs/picked?path={}", enc(path)), None)
            .await
    }

    /// A file the harness stored for a message.
    pub async fn attachment_bytes(&self, file: &str) -> Result<Response> {
        self.raw("GET", format!("/api/files/{}", enc(file)), None)
            .await
    }

    /// An image or a video in the project.
    pub async fn file_bytes(&self, project: &str, path: &str) -> Result<Response> {
        self.raw(
            "GET",
            format!(
                "/api/projects/file?project={}&raw=1&path={}",
                enc(project),
                enc(path)
            ),
            None,
        )
        .await
    }

    fn set_projects(&self, wire: p::Projects) -> Vec<Project> {
        self.recall().projects.clone_from(&wire.projects);
        map::projects(&wire.projects)
    }

    pub async fn add_project(&self, path: &str) -> Result<Vec<Project>> {
        let wire = self
            .send(
                "POST",
                "/api/projects",
                &p::ProjectPath { path: path.into() },
            )
            .await?;
        Ok(self.set_projects(wire))
    }

    pub async fn reorder_projects(&self, paths: Vec<String>) -> Result<Vec<Project>> {
        let wire = self
            .send("PUT", "/api/projects", &p::ProjectOrder { paths })
            .await?;
        Ok(self.set_projects(wire))
    }

    pub async fn remove_project(&self, path: &str) -> Result<Vec<Project>> {
        let wire = self
            .send(
                "DELETE",
                "/api/projects",
                &p::ProjectPath { path: path.into() },
            )
            .await?;
        Ok(self.set_projects(wire))
    }

    pub async fn find_files(&self, project: &str, q: &str) -> Result<Vec<String>> {
        let wire: p::FoundFiles = self
            .get(format!(
                "/api/projects/files?project={}&q={}",
                enc(project),
                enc(q)
            ))
            .await?;
        Ok(wire.files.into_iter().filter(|f| !f.is_empty()).collect())
    }

    pub async fn list_sessions(&self, project: &str) -> Result<Vec<Session>> {
        let wire: p::SessionList = self
            .get(format!("/api/sessions?project={}", enc(project)))
            .await?;
        let list: Vec<Session> = wire
            .sessions
            .into_iter()
            .map(|s| map::summary(s.id, s.project, s.model, s.title, &s.updated, s.parent))
            .collect();
        let mut recall = self.recall();
        for s in &list {
            recall.summaries.insert(s.id.clone(), s.clone());
        }
        Ok(list)
    }

    pub async fn create_session(&self, project: &str) -> Result<Session> {
        let s: p::CreatedSession = self
            .send(
                "POST",
                "/api/sessions",
                &p::CreateSession {
                    project: project.into(),
                },
            )
            .await?;
        let session = map::summary(s.id, s.project, s.model, s.title, &s.updated, String::new());
        self.recall()
            .summaries
            .insert(session.id.clone(), session.clone());
        Ok(session)
    }

    pub async fn get_session(&self, id: &str) -> Result<Transcript> {
        let mut wire: p::SessionSnapshot = self.get(format!("/api/sessions/{}", enc(id))).await?;
        if wire.id.is_empty() {
            wire.id = id.into();
        }
        let highest = wire
            .entries
            .iter()
            .filter(|e| e.visible != Some(false))
            .map(|e| e.seq)
            .max()
            .unwrap_or(0)
            .max(0);
        let last_seq = wire.last_seq.unwrap_or(highest);
        let known = self.recall().summaries.get(&wire.id).cloned();
        let (transcript, opened) = map::transcript(wire, known.as_ref());
        let id = transcript.session.id.clone();
        let mut recall = self.recall();
        recall
            .summaries
            .insert(id.clone(), transcript.session.clone());
        recall.seqs.insert(id.clone(), last_seq);
        recall.replies.insert(id, opened);
        Ok(transcript)
    }

    fn session_path(id: &str, tail: &str) -> String {
        format!("/api/sessions/{}{tail}", enc(id))
    }

    pub async fn delete_session(&self, id: &str) -> Result<()> {
        let _: p::OkReply = self.empty("DELETE", Self::session_path(id, "")).await?;
        self.recall().summaries.remove(id);
        Ok(())
    }

    pub async fn rename_session(&self, id: &str, title: &str) -> Result<()> {
        let _: p::SessionTitle = self
            .send(
                "PUT",
                Self::session_path(id, ""),
                &p::RenameSession {
                    title: title.into(),
                },
            )
            .await?;
        if let Some(known) = self.recall().summaries.get_mut(id) {
            known.title = title.into();
        }
        Ok(())
    }

    pub async fn set_mode(&self, id: &str, mode: WorkMode) -> Result<()> {
        let _: p::SessionMode = self
            .send("PUT", Self::session_path(id, "/mode"), &p::SetMode { mode })
            .await?;
        Ok(())
    }

    /// None goes back to the agent's own level.
    pub async fn set_effort(&self, id: &str, effort: Option<Effort>) -> Result<()> {
        let effort = effort.unwrap_or_default();
        let _: p::SessionEffort = self
            .send(
                "PUT",
                Self::session_path(id, "/effort"),
                &p::SetEffort { effort },
            )
            .await?;
        Ok(())
    }

    pub async fn set_routine_mode(&self, id: &str, permissions: PermMode) -> Result<()> {
        let body = p::SetPermissions { permissions };
        let _: p::SessionPermissions = self
            .send("PUT", Self::session_path(id, "/permissions"), &body)
            .await?;
        Ok(())
    }

    /// `effort` is Some(None) to go back to the agent's level and None to leave it.
    pub async fn send_message(
        &self,
        id: &str,
        text: &str,
        files: Vec<String>,
        mode: Option<WorkMode>,
        effort: Option<Option<Effort>>,
    ) -> Result<Sent> {
        let body = p::SendMessage {
            text: text.into(),
            attachments: files,
            mode,
            effort: effort.map(|e| e.map(|e| e.as_str().to_owned()).unwrap_or_default()),
        };
        let wire: p::MessageReply = self
            .send("POST", Self::session_path(id, "/message"), &body)
            .await?;
        Ok(if wire.queued {
            Sent {
                queued: true,
                steers: map::steers(wire.steers.unwrap_or_default()),
                ..Default::default()
            }
        } else {
            Sent {
                queued: false,
                seq: wire.seq.unwrap_or(0),
                files: map::attached(wire.attachments.unwrap_or_default()),
                steers: Vec::new(),
            }
        })
    }

    pub async fn resend(&self, id: &str, seq: i64, text: Option<String>) -> Result<()> {
        let _: p::ResendReply = self
            .send(
                "POST",
                Self::session_path(id, "/resend"),
                &p::Resend { seq, text },
            )
            .await?;
        Ok(())
    }

    pub async fn stop(&self, id: &str) -> Result<()> {
        let _: p::StateReply = self
            .post_empty_body(Self::session_path(id, "/stop"))
            .await?;
        Ok(())
    }

    /// False when the reply had nothing left to end.
    pub async fn answer_now(&self, id: &str) -> Result<bool> {
        let wire: p::OkReply = self
            .post_empty_body(Self::session_path(id, "/answer-now"))
            .await?;
        Ok(wire.ok)
    }

    fn steer_path(id: &str, steer: &str, tail: &str) -> String {
        Self::session_path(id, &format!("/steers/{}{tail}", enc(steer)))
    }

    /// A message the turn picked up meanwhile answers 410, which is the false here.
    fn taken<T>(result: Result<T>) -> Result<Option<T>> {
        match result {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.status == 410 => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub async fn edit_steer(&self, id: &str, steer: &str, text: &str) -> Result<bool> {
        let body = p::SteerText { text: text.into() };
        let got = self
            .send::<p::SteersReply>("PUT", Self::steer_path(id, steer, ""), &body)
            .await;
        Ok(Self::taken(got)?.is_some())
    }

    /// None when the turn already picked it up, otherwise a notice naming any of
    /// its files still on disk.
    pub async fn delete_steer(&self, id: &str, steer: &str) -> Result<Option<String>> {
        let got = self
            .empty::<p::SteersReply>("DELETE", Self::steer_path(id, steer, ""))
            .await;
        Ok(Self::taken(got)?.map(|r| r.notice))
    }

    pub async fn send_steer_now(&self, id: &str, steer: &str) -> Result<bool> {
        let got = self
            .post_empty_body::<p::CutReply>(Self::steer_path(id, steer, "/now"))
            .await;
        Ok(Self::taken(got)?.is_some())
    }

    pub async fn compact(&self, id: &str) -> Result<()> {
        let _: p::StateReply = self
            .post_empty_body(Self::session_path(id, "/compact"))
            .await?;
        Ok(())
    }

    pub async fn list_processes(&self, id: &str) -> Result<Vec<Process>> {
        let wire: p::ProcessList = self.get(Self::session_path(id, "/processes")).await?;
        Ok(wire.processes.into_iter().map(map::process).collect())
    }

    fn process_path(id: &str, proc: &str, tail: &str) -> String {
        Self::session_path(id, &format!("/processes/{}{tail}", enc(proc)))
    }

    pub async fn stop_process(&self, id: &str, proc: &str) -> Result<()> {
        let _: p::OkReply = self
            .empty("POST", Self::process_path(id, proc, "/stop"))
            .await?;
        Ok(())
    }

    /// The output and whether it was cut.
    pub async fn process_output(&self, id: &str, proc: &str) -> Result<(String, bool)> {
        let wire: p::ProcessOutput = self.get(Self::process_path(id, proc, "/output")).await?;
        Ok((wire.output, wire.truncated))
    }

    pub async fn shell_action(&self, id: &str, call: &str, action: ShellAction) -> Result<()> {
        let action = match action {
            ShellAction::Background => "background",
            ShellAction::Stop => "stop",
        };
        let path = Self::session_path(id, &format!("/calls/{}/{action}", enc(call)));
        let _: p::OkReply = self.empty("POST", path).await?;
        Ok(())
    }

    pub async fn read_file(&self, project: &str, path: &str) -> Result<ProjectFile> {
        let wire: p::ProjectFile = self
            .get(format!(
                "/api/projects/file?project={}&path={}",
                enc(project),
                enc(path)
            ))
            .await?;
        Ok(ProjectFile {
            path: if wire.path.is_empty() {
                path.into()
            } else {
                wire.path
            },
            kind: map::file_kind(wire.kind),
            bytes: wire.bytes,
            content: wire.content,
        })
    }

    pub async fn list_dir(&self, project: &str, path: &str) -> Result<ProjectDir> {
        let mut wire: ProjectDir = self
            .get(format!(
                "/api/projects/dir?project={}&path={}",
                enc(project),
                enc(path)
            ))
            .await?;
        wire.entries.retain(|e| !e.name.is_empty());
        if wire.path.is_empty() {
            wire.path = path.into();
        }
        Ok(wire)
    }

    pub async fn file_action(&self, project: &str, path: &str, action: FileAction) -> Result<()> {
        let action = match action {
            FileAction::Reveal => "reveal",
            FileAction::Copy => "copy",
            FileAction::Open => "open",
        };
        let path = format!(
            "/api/projects/files/{action}?project={}&path={}",
            enc(project),
            enc(path)
        );
        let _: p::OkReply = self.empty("POST", path).await?;
        Ok(())
    }

    pub async fn get_git(&self, project: &str) -> Result<Git> {
        let wire: p::Git = self
            .get(format!("/api/git?project={}", enc(project)))
            .await?;
        Ok(Git {
            available: wire.available.unwrap_or(true),
            repo: wire.repo,
            status: wire.status.map(|mut s| {
                s.staged = s.staged.into_iter().map(map::git_file).collect();
                s.unstaged = s.unstaged.into_iter().map(map::git_file).collect();
                s
            }),
        })
    }

    pub async fn git_log(&self, project: &str) -> Result<Vec<GitCommit>> {
        let wire: p::GitLog = self
            .get(format!("/api/git/log?project={}", enc(project)))
            .await?;
        Ok(wire.commits)
    }

    pub async fn git_show(&self, project: &str, hash: &str) -> Result<Vec<GitCommitFile>> {
        let mut wire: p::GitShow = self
            .get(format!(
                "/api/git/show?project={}&hash={}",
                enc(project),
                enc(hash)
            ))
            .await?;
        for f in &mut wire.files {
            if f.state == p::GitState::default() {
                f.state = p::GitState::Changed;
            }
        }
        Ok(wire.files)
    }

    pub async fn git_branches(&self, project: &str) -> Result<GitBranches> {
        let mut wire: GitBranches = self
            .get(format!("/api/git/branches?project={}", enc(project)))
            .await?;
        wire.remote.get_or_insert_default();
        Ok(wire)
    }

    pub async fn git_patch(&self, project: &str) -> Result<String> {
        let wire: p::GitPatch = self
            .get(format!("/api/git/patch?project={}", enc(project)))
            .await?;
        Ok(wire.patch)
    }

    pub async fn git_init(&self, project: &str) -> Result<()> {
        let body = p::GitAction {
            project: project.into(),
            ..Default::default()
        };
        let _: p::OkReply = self.send("POST", "/api/git/init", &body).await?;
        Ok(())
    }

    pub async fn git_action(
        &self,
        project: &str,
        op: GitOp,
        mut body: p::GitAction,
    ) -> Result<GitActionReply> {
        body.project = project.into();
        self.send("POST", format!("/api/git/{}", op.as_str()), &body)
            .await
    }

    pub async fn git_draft(&self, session: &str) -> Result<GitDraft> {
        self.post_empty_body(Self::session_path(session, "/git/draft"))
            .await
    }

    pub async fn list_allowlist(&self, project: &str) -> Result<Vec<String>> {
        let wire: p::Allowlist = self
            .get(format!("/api/allowlist?project={}", enc(project)))
            .await?;
        Ok(wire.prefixes)
    }

    pub async fn remove_allowed(&self, project: &str, prefix: &str) -> Result<Vec<String>> {
        let body = p::AllowRemove {
            project: project.into(),
            prefix: prefix.into(),
        };
        let wire: p::Allowlist = self.send("DELETE", "/api/allowlist", &body).await?;
        Ok(wire.prefixes)
    }

    fn agents(wire: p::Agents) -> Vec<Agent> {
        wire.agents.into_iter().map(map::agent).collect()
    }

    pub async fn list_agents(&self) -> Result<Vec<Agent>> {
        Ok(Self::agents(self.get("/api/agents").await?))
    }

    pub async fn create_agent(&self, patch: &p::AgentPatch) -> Result<Agent> {
        let wire: p::Agents = self.send("POST", "/api/agents", patch).await?;
        Ok(map::agent(wire.saved.unwrap_or_default()))
    }

    pub async fn update_agent(&self, id: &str, patch: &p::AgentPatch) -> Result<Agent> {
        let wire: p::Agents = self
            .send("PUT", format!("/api/agents/{}", enc(id)), patch)
            .await?;
        Ok(map::agent(wire.saved.unwrap_or_default()))
    }

    pub async fn delete_agent(&self, id: &str) -> Result<Vec<Agent>> {
        Ok(Self::agents(
            self.empty("DELETE", format!("/api/agents/{}", enc(id)))
                .await?,
        ))
    }

    pub async fn select_agent(&self, id: &str) -> Result<Vec<Agent>> {
        Ok(Self::agents(
            self.post_empty_body(format!("/api/agents/{}/select", enc(id)))
                .await?,
        ))
    }

    /// Reads one address, saved or not. An agent id fills in what is not given.
    pub async fn probe_agent(&self, at: &p::AgentProbeRequest, refresh: bool) -> Result<Probe> {
        let path = if refresh {
            "/api/agents/probe?refresh=1"
        } else {
            "/api/agents/probe"
        };
        Ok(map::probe(self.send("POST", path, at).await?))
    }

    pub async fn decide(&self, permission: &str, decision: &PermissionDecision) -> Result<()> {
        let _: p::OkReply = self
            .send(
                "POST",
                format!("/api/permissions/{}", enc(permission)),
                &decision.wire(),
            )
            .await?;
        Ok(())
    }

    pub async fn answer(&self, question: &str, answer: &p::Answer) -> Result<()> {
        let _: p::OkReply = self
            .send("POST", format!("/api/questions/{}", enc(question)), answer)
            .await?;
        Ok(())
    }

    pub async fn get_tools(&self) -> Result<ToolDebug> {
        let mut wire: ToolDebug = self.get("/api/tools").await?;
        for set in ["full", "minimal", "readonly"] {
            wire.sent.entry(set.into()).or_default();
            wire.prompts.entry(set.into()).or_default();
        }
        Ok(wire)
    }

    pub async fn get_memory(&self) -> Result<Memory> {
        self.get("/api/memory").await
    }

    /// base is the list that was edited. replace writes over an unreadable file.
    pub async fn save_memory(
        &self,
        base: Vec<String>,
        notes: Vec<String>,
        replace: bool,
    ) -> Result<Vec<String>> {
        let wire: Memory = self
            .send(
                "PUT",
                "/api/memory",
                &p::MemorySave {
                    base,
                    notes,
                    replace,
                },
            )
            .await?;
        Ok(wire.notes)
    }

    pub async fn list_routines(&self) -> Result<Vec<Routine>> {
        let wire: p::Routines = self.get("/api/routines").await?;
        Ok(wire.routines.into_iter().map(map::routine).collect())
    }

    /// An empty id is a new routine. Answers the routine's id.
    pub async fn save_routine(&self, id: &str, routine: &RoutineDraft) -> Result<String> {
        let (method, path) = if id.is_empty() {
            ("POST", "/api/routines".to_owned())
        } else {
            ("PUT", format!("/api/routines/{}", enc(id)))
        };
        let wire: p::RoutineSaved = self.send(method, path, routine).await?;
        Ok(wire.id)
    }

    pub async fn delete_routine(&self, id: &str) -> Result<()> {
        let _: p::Routines = self
            .empty("DELETE", format!("/api/routines/{}", enc(id)))
            .await?;
        Ok(())
    }

    pub async fn run_routine(&self, id: &str) -> Result<()> {
        let _: RoutineRun = self
            .post_empty_body(format!("/api/routines/{}/run", enc(id)))
            .await?;
        Ok(())
    }

    pub async fn update_config(&self, patch: &p::ConfigPatch) -> Result<Config> {
        let wire: p::Config = self.send("PUT", "/api/config", patch).await?;
        let projects = self.recall().projects.clone();
        Ok(map::config(wire, &projects))
    }

    pub async fn update_search(&self, patch: &p::SearchPatch) -> Result<SearchConfig> {
        let wire: p::SearchReply = self.send("PUT", "/api/search", patch).await?;
        Ok(map::search(wire.search))
    }

    /// One billed request. A failure is in the answer.
    pub async fn probe_search(&self, at: &p::SearchProbeRequest) -> Result<ProbeResult> {
        self.send("POST", "/api/search/probe", at).await
    }

    pub async fn list_mcp(&self) -> Result<Vec<McpServer>> {
        let wire: p::McpServers = self.get("/api/mcp").await?;
        Ok(wire.servers.into_iter().map(map::mcp).collect())
    }

    pub async fn save_mcp(&self, servers: Vec<McpServerRecord>) -> Result<Vec<McpServer>> {
        let wire: p::McpServers = self
            .send("PUT", "/api/mcp", &p::McpSave { servers })
            .await?;
        Ok(wire.servers.into_iter().map(map::mcp).collect())
    }

    pub async fn probe_mcp(&self, server: &McpServerRecord) -> Result<McpProbe> {
        self.send("POST", "/api/mcp/probe", server).await
    }

    /// The session's stream, from where its last snapshot left off.
    pub fn events(&self, session: &str) -> SessionStream {
        SessionStream::new(self.clone(), session.to_owned())
    }

    /// Every session's state, open or not.
    pub fn watch_sessions(&self) -> FeedStream {
        FeedStream::new(self.clone())
    }
}
