use super::completions::{CHAT_PATH, MODELS_PATH, State, base_body, no_model};
use super::json::{Object, error_field, query_escape};
use crate::registry::{Spec, sampling};
use crate::{
    Backend, Caps, ChatRequest, Client, Effort, Error, Features, Future, Info, Model, ModelStatus,
    OnEvent, Props, Ready, Reply, ServerMode,
};
use serde_json::Value;
use std::collections::BTreeMap;
use tokio_util::sync::CancellationToken;

inventory::submit! {
    Spec {
        name: "llamacpp",
        label: "llama.cpp",
        hint: "A llama.cpp server, one model or a router.",
        sampling: &[
            sampling::TEMPERATURE,
            sampling::TOP_P,
            sampling::TOP_K,
            sampling::REPEAT_PENALTY,
            sampling::SEED,
        ],
        order: 10,
        default: true,
        key_header: None,
        new: |c| Box::new(Llama::new(c, |_| Ok(Features::default()))),
    }
}

/// The properties endpoint. With no query it reports the server, and with a
/// model named it reports that model.
const PROPS_PATH: &str = "/props";

/// Reads what a server adds to a properties response beyond llama.cpp's fields.
pub type ReadFeatures = fn(&str) -> serde_json::Result<Features>;

/// A llama.cpp server, holding one model or routing to many.
pub struct Llama {
    pub client: Client,
    features: ReadFeatures,
}

gostd::go_struct! {
    /// One properties response, for the server or for a model.
    pub struct PropsBody {
        pub role: String => "role",
        pub models_autoload: bool => "models_autoload",
        pub model_alias: String => "model_alias",
        pub build_info: String => "build_info",
        pub total_slots: i64 => "total_slots",
        pub is_sleeping: bool => "is_sleeping",
        pub chat_template_caps: Option<BTreeMap<String, Value>> => "chat_template_caps",
        pub generation: Option<Generation> => "default_generation_settings",
    }
    pub struct Generation {
        pub n_ctx: i64 => "n_ctx",
    }
    pub struct ModelsBody {
        pub data: Vec<ModelEntry> => "data",
    }
    pub struct ModelEntry {
        pub id: String => "id",
        pub status: Option<StatusBody> => "status",
        pub architecture: Option<Architecture> => "architecture",
        pub meta: Option<Meta> => "meta",
    }
    pub struct StatusBody {
        pub value: String => "value",
        pub failed: bool => "failed",
        pub exit_code: i64 => "exit_code",
        pub args: Vec<String> => "args",
    }
    pub struct Architecture {
        pub input_modalities: Vec<String> => "input_modalities",
    }
    pub struct Meta {
        pub n_ctx: i64 => "n_ctx",
    }
}

impl PropsBody {
    fn n_ctx(&self) -> i64 {
        self.generation.as_ref().map_or(0, |g| g.n_ctx)
    }

    fn into_props(self, features: Features) -> Props {
        let n_ctx = self.n_ctx();
        let caps = self.chat_template_caps.map_or_else(Caps::default, |found| {
            let has = |name: &str| found.get(name).and_then(Value::as_bool) == Some(true);
            Caps {
                known: true,
                tool_calls: has("supports_tool_calls"),
                parallel_tool_calls: has("supports_parallel_tool_calls"),
                reasoning_effort: has("supports_reasoning_effort"),
                system_role: has("supports_system_role"),
                preserve_reasoning: has("supports_preserve_reasoning"),
            }
        });
        Props {
            model: self.model_alias,
            n_ctx,
            total_slots: self.total_slots,
            build: self.build_info,
            sleeping: self.is_sleeping,
            caps,
            features,
        }
    }
}

impl Llama {
    pub fn new(client: Client, features: ReadFeatures) -> Self {
        Llama { client, features }
    }

    async fn read(
        &self,
        cancel: &CancellationToken,
        op: &'static str,
        model: &str,
        url: &str,
    ) -> Result<(PropsBody, Features), Error> {
        let raw: gostd::Raw = self.client.get_json(cancel, op, model, url, &[]).await?;
        let both =
            gostd::from_str(raw.get()).and_then(|body| Ok((body, (self.features)(raw.get())?)));
        both.map_err(|_| self.client.unreadable(op))
    }

    pub async fn send(
        &self,
        cancel: &CancellationToken,
        req: &ChatRequest,
        headers: &[(&str, &str)],
        on: OnEvent<'_>,
        is_overflow: fn(&[u8]) -> bool,
    ) -> (Reply, Result<(), Error>) {
        let body = match build_body(req) {
            Ok(body) => body,
            Err(e) => return (Reply::default(), Err(Error::build(e))),
        };
        let sent = self.client.stream(
            cancel,
            CHAT_PATH,
            body,
            headers,
            &req.model,
            State::default(),
            on,
        );
        let (reply, end) = sent.await;
        (reply, end.map_err(|e| e.mark_overflow(is_overflow)))
    }
}

impl Backend for Llama {
    /// Names no model, so it can never load one. Any role but "router" is a
    /// server with a single model.
    fn detect<'a>(&'a self, cancel: &'a CancellationToken) -> Future<'a, Result<Info, Error>> {
        Box::pin(async move {
            let url = model_url(&self.client.base_url, "", false);
            let (body, _) = self.read(cancel, "detect", "", &url).await?;
            if body.role == "router" {
                return Ok(Info {
                    mode: ServerMode::Router,
                    build: body.build_info,
                    autoload: body.models_autoload,
                    ..Info::default()
                });
            }
            Ok(Info {
                mode: ServerMode::Single,
                n_ctx: body.n_ctx(),
                build: body.build_info,
                model: body.model_alias,
                autoload: false,
            })
        })
    }

    /// Names no model, so it cannot load one.
    fn models<'a>(
        &'a self,
        cancel: &'a CancellationToken,
    ) -> Future<'a, Result<Vec<Model>, Error>> {
        Box::pin(async move {
            let url = format!("{}{MODELS_PATH}", self.client.base_url);
            let body: ModelsBody = self
                .client
                .get_json(cancel, "models", "", &url, &[])
                .await?;
            Ok(body
                .data
                .into_iter()
                .filter(|e| !e.id.is_empty())
                .map(ModelEntry::into_model)
                .collect())
        })
    }

    /// Nothing about a router's model can be read until it is loaded, so this
    /// is the one request that may name a model with autoload on. A server
    /// with a single model has nothing to load.
    fn prepare<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        model: &'a str,
    ) -> Future<'a, Result<Ready, Error>> {
        Box::pin(async move {
            let base = &self.client.base_url;
            let (body, features) = self
                .read(cancel, "prepare", "", &model_url(base, "", false))
                .await?;
            if body.role != "router" {
                return Ok(body.into_props(features).ready("props"));
            }
            if model.is_empty() {
                return Err(no_model("prepare"));
            }
            let models = self.models(cancel).await.unwrap_or_default();
            let loaded = models
                .iter()
                .any(|m| m.id == model && m.status == ModelStatus::Loaded);
            let url = model_url(base, model, !loaded);
            let (body, features) = self.read(cancel, "prepare", model, &url).await?;
            Ok(body.into_props(features).ready("props"))
        })
    }

    /// A model that is not loaded answers 4xx rather than being started.
    fn props<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        model: &'a str,
    ) -> Future<'a, Result<Props, Error>> {
        Box::pin(async move {
            let url = model_url(&self.client.base_url, model, false);
            let (body, features) = self.read(cancel, "props", model, &url).await?;
            Ok(body.into_props(features))
        })
    }

    fn chat<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        req: &'a ChatRequest,
        on: OnEvent<'a>,
    ) -> Future<'a, (Reply, Result<(), Error>)> {
        Box::pin(self.send(cancel, req, &[], on, is_overflow))
    }
}

impl ModelEntry {
    fn into_model(self) -> Model {
        let status = self.status.unwrap_or_default();
        let mut m = Model {
            id: self.id,
            status: match status.value.as_str() {
                "" => ModelStatus::Unloaded,
                value => ModelStatus::from(value),
            },
            failed: status.failed,
            exit_code: status.exit_code,
            modalities: self.architecture.unwrap_or_default().input_modalities,
            ..Model::default()
        };
        let sizes = [
            (self.meta.map_or(0, |m| m.n_ctx), "meta"),
            (ctx_from_args(&status.args), "args"),
        ];
        if let Some((n, source)) = sizes.into_iter().find(|(n, _)| *n > 0) {
            m.ctx_hint = n;
            source.clone_into(&mut m.ctx_source);
        }
        m
    }
}

/// Recognises the refusal of a prompt longer than the slot's context.
pub fn is_overflow(body: &[u8]) -> bool {
    error_field(body, "type") == "exceed_context_size_error"
}

/// The address of a properties read. Autoload says whether the server may
/// start the model to answer, so every caller states which it is asking for.
fn model_url(base: &str, model: &str, autoload: bool) -> String {
    if model.is_empty() {
        return format!("{base}{PROPS_PATH}");
    }
    format!(
        "{base}{PROPS_PATH}?autoload={autoload}&model={}",
        query_escape(model)
    )
}

/// The launch context size divided by the slot count, which is what one
/// conversation gets. Zero when the arguments did not say.
fn ctx_from_args(args: &[String]) -> i64 {
    let (mut size, mut slots) = (0, 1);
    for pair in args.windows(2) {
        let to = match pair[0].as_str() {
            "--ctx-size" | "-c" => &mut size,
            "--parallel" | "-np" => &mut slots,
            _ => continue,
        };
        if let Ok(n @ 1..) = pair[1].parse::<i64>() {
            *to = n;
        }
    }
    size / slots
}

/// Renders the wire request, with the fields llama.cpp adds: a reasoning
/// format it can parse back out, its own sampling, and the thinking settings.
pub fn build_body(req: &ChatRequest) -> Result<Vec<u8>, String> {
    let mut body = base_body(req)?;
    body.set("reasoning_format", "deepseek");
    if let Some(k) = req.top_k {
        body.set("top_k", &k);
    }
    body.set_float("repeat_penalty", req.repeat_penalty)?;

    let mut template = Vec::new();
    match &req.effort {
        Effort::Auto => {}
        Effort::Off => {
            body.set("reasoning_budget", &0);
            template.push(("enable_thinking", false));
        }
        level if req.caps.known && req.caps.reasoning_effort => body.set("reasoning_effort", level),
        // A template that takes no named level gets a budget. Minus one is
        // unbounded, and there is nothing above that to ask for.
        Effort::Low => body.set("reasoning_budget", &2048),
        Effort::Medium => body.set("reasoning_budget", &8192),
        Effort::High | Effort::XHigh => body.set("reasoning_budget", &-1),
        Effort::Other(_) => {}
    }
    if req.caps.known && req.caps.preserve_reasoning {
        template.push(("preserve_reasoning", req.preserve_reasoning));
    }
    if !template.is_empty() {
        let template = template
            .iter()
            .fold(Object::new(), |o, (k, v)| o.with(k, v));
        body.put("chat_template_kwargs", template.into_bytes());
    }
    Ok(body.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_address_states_autoload() {
        let base = "http://example";
        let read = model_url(base, "Beta 30B Q5", false);
        assert_eq!(
            read,
            "http://example/props?autoload=false&model=Beta+30B+Q5"
        );
        assert!(model_url(base, "Beta 30B Q5", true).contains("autoload=true"));
        assert_eq!(model_url(base, "", false), "http://example/props");
    }

    #[test]
    fn context_is_divided_by_the_slots() {
        let ctx =
            |line: &str| ctx_from_args(&line.split(' ').map(str::to_owned).collect::<Vec<_>>());
        assert_eq!(ctx("llama-server -c 8192 -np 2"), 4096);
        assert_eq!(ctx("--ctx-size 8192 --parallel 0"), 8192);
        assert_eq!(ctx("--parallel 4 --ctx-size"), 0);
    }
}
