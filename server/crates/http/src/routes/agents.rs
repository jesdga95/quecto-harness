//! The agents: the list, its writes, and reading one address.

use crate::App;
use crate::body::{Patch, body};
use crate::reply::{self, Obj, Reply};
use crate::request::Req;
use config::{Agent, Config, Effort};
use hyper::StatusCode;
use serde::Serialize;
use std::sync::Arc;

body! {
    struct AgentBody("agentBody", "server.agentBody") {
        name: Option<String> => "name",
        enabled: Option<bool> => "enabled",
        calls: Patch<Vec<String>> => "calls",
        url: Option<String> => "url",
        key: Option<String> => "key",
        protocol: Option<String> => "protocol",
        model: Option<String> => "model",
        effort: Option<String> => "effort",
        preserve_reasoning: Option<bool> => "preserve_reasoning",
        temperature: Patch<f64> => "temperature",
        top_p: Patch<f64> => "top_p",
        top_k: Patch<i64> => "top_k",
        repeat_penalty: Patch<f64> => "repeat_penalty",
        max_tokens: Patch<i64> => "max_tokens",
        max_context: Patch<i64> => "max_context",
        seed: Patch<i64> => "seed",
        concurrency: Option<i64> => "concurrency",
        description: Option<String> => "description",
        instructions: Option<String> => "instructions",
    }
    struct Probe("", "struct { Agent string \"json:\\\"agent\\\"\"; URL *string \"json:\\\"url\\\"\"; Key *string \"json:\\\"key\\\"\"; Protocol *string \"json:\\\"protocol\\\"\" }") {
        agent: String => "agent",
        url: Option<String> => "url",
        key: Option<String> => "key",
        protocol: Option<String> => "protocol",
    }
}

pub fn not_an_address(text: &str) -> String {
    format!("Address \"{text}\" is not an http or https URL with a host")
}

fn not_a_protocol(text: &str) -> String {
    format!("Protocol \"{text}\" is not {}", llm::protocol_names())
}

/// An address as it is stored.
fn address(text: &str) -> String {
    gostd::text::trim(text).trim_end_matches('/').to_owned()
}

impl AgentBody {
    /// Refuses a value the agent cannot hold, before anything is written.
    fn check(&self) -> Result<(), String> {
        if let Some(url) = &self.url
            && !gostd::text::trim(url).is_empty()
            && config::valid_address(gostd::text::trim(url)).is_none()
        {
            return Err(not_an_address(url));
        }
        if let Some(p) = &self.protocol
            && !llm::is_protocol(p)
        {
            return Err(not_a_protocol(p));
        }
        if let Some(e) = &self.effort
            && !llm::valid_effort(e)
        {
            return Err(format!("Effort \"{e}\" is not {}", config::EFFORT_NAMES));
        }
        let left = "send null to leave it to the model server";
        let real = [
            (self.temperature.value, 2.0, "Temperature is outside 0 to 2"),
            (self.top_p.value, 1.0, "Top p is outside 0 to 1"),
        ];
        for (value, most, text) in real {
            if value.is_some_and(|v| !(0.0..=most).contains(&v)) {
                return Err(format!("{text}: {left}"));
            }
        }
        if self.top_k.value.is_some_and(|v| !(0..=1000).contains(&v)) {
            return Err(format!("Top k is outside 0 to 1000: {left}"));
        }
        if self
            .repeat_penalty
            .value
            .is_some_and(|v| !(0.0..=2.0).contains(&v))
        {
            return Err(format!("Repeat penalty is outside 0 to 2: {left}"));
        }
        if self
            .max_tokens
            .value
            .is_some_and(|v| !(1..=1_000_000).contains(&v))
        {
            return Err(format!("Max output tokens is outside 1 to 1000000: {left}"));
        }
        let window = config::CONTEXT_FLOOR..=config::CONTEXT_CEILING;
        if self.max_context.value.is_some_and(|v| !window.contains(&v)) {
            return Err(format!(
                "Max context is outside {} to {}: send null to take what the model server reports",
                config::CONTEXT_FLOOR,
                config::CONTEXT_CEILING
            ));
        }
        if self
            .concurrency
            .is_some_and(|v| !(1..=config::MAX_CONCURRENCY).contains(&v))
        {
            return Err(format!(
                "Concurrency is outside 1 to {}: one agent works alone",
                config::MAX_CONCURRENCY
            ));
        }
        if self
            .description
            .as_ref()
            .is_some_and(|d| gostd::text::trim(d).len() > config::MAX_DESCRIPTION)
        {
            return Err(format!(
                "Description is longer than {} characters: it is one line in a list the other agents read",
                config::MAX_DESCRIPTION
            ));
        }
        Ok(())
    }

    /// Folds the body over an agent.
    fn apply(&self, a: &mut Agent) {
        fn set<T: Clone>(to: &mut T, from: &Option<T>) {
            if let Some(v) = from {
                to.clone_from(v);
            }
        }
        fn patch<T: Copy>(to: &mut Option<T>, from: &Patch<T>) {
            if from.set {
                *to = from.value;
            }
        }
        set(&mut a.name, &self.name);
        set(&mut a.enabled, &self.enabled);
        if self.calls.set {
            a.calls = self.calls.value.clone().unwrap_or_default();
        }
        if let Some(url) = &self.url {
            a.url = address(url);
        }
        set(&mut a.key, &self.key);
        set(&mut a.protocol, &self.protocol);
        set(&mut a.model, &self.model);
        if let Some(effort) = &self.effort {
            a.effort = Effort::from(effort.as_str());
        }
        set(&mut a.preserve_reasoning, &self.preserve_reasoning);
        patch(&mut a.temperature, &self.temperature);
        patch(&mut a.top_p, &self.top_p);
        patch(&mut a.top_k, &self.top_k);
        patch(&mut a.repeat_penalty, &self.repeat_penalty);
        patch(&mut a.max_tokens, &self.max_tokens);
        patch(&mut a.max_context, &self.max_context);
        patch(&mut a.seed, &self.seed);
        set(&mut a.concurrency, &self.concurrency);
        if let Some(d) = &self.description {
            a.description = gostd::text::trim(d).to_owned();
        }
        set(&mut a.instructions, &self.instructions);
    }
}

/// The one wire shape of an agent.
#[derive(Serialize)]
pub struct AgentJson {
    id: String,
    name: String,
    enabled: bool,
    calls: Vec<String>,
    url: String,
    key: String,
    protocol: String,
    model: String,
    effort: String,
    preserve_reasoning: bool,
    temperature: Option<f64>,
    top_p: Option<f64>,
    top_k: Option<i64>,
    repeat_penalty: Option<f64>,
    max_tokens: Option<i64>,
    max_context: Option<i64>,
    seed: Option<i64>,
    concurrency: i64,
    description: String,
    instructions: String,
}

impl From<&Agent> for AgentJson {
    fn from(a: &Agent) -> Self {
        let a = a.clone();
        AgentJson {
            id: a.id,
            name: a.name,
            enabled: a.enabled,
            calls: a.calls,
            url: a.url,
            key: a.key,
            protocol: a.protocol,
            model: a.model,
            effort: a.effort.as_str().to_owned(),
            preserve_reasoning: a.preserve_reasoning,
            temperature: a.temperature,
            top_p: a.top_p,
            top_k: a.top_k,
            repeat_penalty: a.repeat_penalty,
            max_tokens: a.max_tokens,
            max_context: a.max_context,
            seed: a.seed,
            concurrency: a.concurrency,
            description: a.description,
            instructions: a.instructions,
        }
    }
}

pub fn agents(list: &[Agent]) -> Vec<AgentJson> {
    list.iter().map(AgentJson::from).collect()
}

fn written(status: StatusCode, cfg: &Config, saved: Option<&Agent>) -> Reply {
    let mut out = Obj::new()
        .put("agents", &agents(&cfg.agents))
        .put("agent", &cfg.agent_id);
    if let Some(a) = saved {
        out.set("saved", &AgentJson::from(a));
    }
    reply::json(status, &out)
}

fn refused(e: &config::Error) -> Reply {
    let status = match e {
        config::Error::NoSuchAgent => StatusCode::NOT_FOUND,
        e if e.to_string().contains("already exists") => StatusCode::CONFLICT,
        _ => StatusCode::BAD_REQUEST,
    };
    reply::error(status, e.to_string())
}

/// Keeps the clients to the addresses in use, and reads the active agent again
/// when a write moved it or changed it. `was` is the selection before.
fn after_write(app: &Arc<App>, id: &str, was: &str) {
    app.pool.retain(&app.cfg.agent_keys());
    let cfg = app.cfg.config();
    if cfg.agent_id == id || cfg.agent_id != was {
        app.engine.set_agent();
        app.detect();
    }
}

async fn checked(req: &mut Req) -> Result<AgentBody, Reply> {
    let body: AgentBody = req.json().await?;
    match body.check() {
        Ok(()) => Ok(body),
        Err(e) => Err(reply::error(StatusCode::BAD_REQUEST, e)),
    }
}

pub async fn list(app: &Arc<App>) -> Reply {
    app.blocking(|app| written(StatusCode::OK, &app.cfg.config(), None))
        .await
}

pub async fn create(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let body = checked(&mut req).await?;
    Ok(app
        .blocking(move |app| {
            let mut a = Agent::default();
            body.apply(&mut a);
            let was = app.cfg.config().agent_id;
            match app.cfg.add_agent(a) {
                Ok((cfg, stored)) => {
                    after_write(app, &stored.id, &was);
                    written(StatusCode::CREATED, &cfg, Some(&stored))
                }
                Err(e) => refused(&e),
            }
        })
        .await)
}

pub async fn update(app: &Arc<App>, mut req: Req, id: String) -> Result<Reply, Reply> {
    let body = checked(&mut req).await?;
    Ok(app
        .blocking(move |app| {
            let was = app.cfg.config();
            let before = was.agent_by_id(&id).cloned();
            match app.cfg.update_agent(&id, |a| body.apply(a)) {
                Ok((cfg, stored)) => {
                    // A moved address or key leaves a reading of something
                    // else, and sessions holding a window it may not have.
                    if let Some(before) = before
                        && (stored.url != before.url || stored.key != before.key)
                    {
                        app.forget(&before);
                        app.engine.forget(&id);
                    }
                    after_write(app, &stored.id, &was.agent_id);
                    written(StatusCode::OK, &cfg, Some(&stored))
                }
                Err(e) => refused(&e),
            }
        })
        .await)
}

pub async fn remove(app: &Arc<App>, id: String) -> Reply {
    app.blocking(move |app| {
        let gone = app.cfg.config().agent_by_id(&id).cloned();
        match app.cfg.remove_agent(&id) {
            Ok(cfg) => {
                if let Some(gone) = gone {
                    app.forget(&gone);
                }
                app.engine.set_agent();
                written(StatusCode::OK, &cfg, None)
            }
            Err(e) => refused(&e),
        }
    })
    .await
}

/// A half-configured agent may be selected: what it lacks is reported when a
/// message is sent.
pub async fn select(app: &Arc<App>, id: String) -> Reply {
    app.blocking(move |app| match app.cfg.select_agent(&id) {
        Ok(cfg) => {
            app.engine.set_agent();
            if cfg.agent().is_some() {
                app.detect();
            }
            written(StatusCode::OK, &cfg, None)
        }
        Err(e) => refused(&e),
    })
    .await
}

/// Reads one address and answers with what it said, well or not: the dialog
/// draws a failure inside the form.
pub async fn probe(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let body: Probe = req.json().await?;
    let cfg = app.cfg.config();
    let mut a = cfg.agent_by_id(&body.agent).cloned().unwrap_or_default();
    if let Some(url) = &body.url {
        a.url = address(url);
    }
    if let Some(key) = body.key {
        a.key = key;
    }
    if let Some(protocol) = body.protocol {
        if !llm::is_protocol(&protocol) {
            return Err(reply::error(
                StatusCode::BAD_REQUEST,
                not_a_protocol(&protocol),
            ));
        }
        a.protocol = protocol;
    }
    if !a.url.is_empty() && config::valid_address(&a.url).is_none() {
        return Err(reply::error(
            StatusCode::BAD_REQUEST,
            not_an_address(&a.url),
        ));
    }
    let refresh = req.query("refresh") == "1";
    let out = app.reading(&a, refresh, &req.gone).await;
    Ok(reply::ok(&out))
}
