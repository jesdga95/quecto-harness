//! Runs read, read_image, grep, web_search, write, edit, bash and the tools of
//! MCP servers. It knows nothing about who approved a call: the path guard is
//! its only policy, and web_search and the MCP tools have no path to guard. An
//! error is the sentence the model reads.

#[macro_use]
pub mod args;
mod attach;
mod bytes;
mod debug;
mod find;
mod glob;
mod image;
mod mcp;
mod path;
mod re2;
mod read;
mod replace;
mod schemas;
mod seen;
mod shell;
mod shellreads;
mod sniff;
mod truncate;
mod view;
mod walk;
mod web;
mod write;

#[cfg(test)]
mod golden;
#[cfg(test)]
mod tests;

use config::Config;
use mcp_types::Offered;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

pub use attach::{Attached, MAX_ATTACHMENT, MAX_DOCUMENT, MAX_IMAGE, MAX_VIDEO, read_attachment};
pub use debug::debug_tools;
pub use find::FindArgs;
pub use image::{Image, ReadImageArgs};
pub use mcp::{McpCaller, McpCalling};
pub use read::ReadFileArgs;
pub use replace::{ReplaceInFileArgs, Replacement};
pub use schemas::{
    Offer, RememberArgs, ScheduleArgs, all_count, in_set, known, linked, names, pick, schemas,
};
pub use seen::Seen;
pub use shell::{Exit, OnLine, Proc, RunShellArgs};
pub use sniff::{content_type, looks_like_image, mime};
pub use truncate::truncate;
pub use view::{View, ViewError, find_files, list_dir, locate, view_file};
pub use web::WebSearchArgs;
pub use write::WriteFileArgs;

/// Runs the tools against one project. Relative paths are taken from the root,
/// and no path may enter the hidden folder.
#[derive(Clone, Default)]
pub struct Runner {
    pub root: String,
    pub shell: String,
    pub timeout: Duration,
    pub max_timeout: Duration,
    pub output_limit: usize,
    pub read_limit: usize,
    pub read_lines: i64,

    /// The provider web_search reaches, with its limits. They are read from the
    /// config the offer is computed from, so the two cannot disagree.
    pub search: Option<Arc<dyn search::Provider>>,
    pub search_hits: i64,
    pub search_chars: i64,
    pub search_timeout: Duration,

    /// What the session has read. None runs the tools without that check.
    pub seen: Option<Arc<Seen>>,

    /// The harness's own state folder, which holds the token and the allowlist.
    pub(crate) hidden: String,
    /// Where a command whose output was cut saves all of it.
    pub(crate) spill: String,

    /// How long a bash call is waited on before it moves to the background.
    /// Zero waits for its timeout.
    pub background_after: Duration,

    /// Runs the MCP tools this turn offers, by the name each is sent under.
    pub mcp: Option<Arc<dyn McpCaller>>,
    pub mcp_tools: HashMap<String, Offered>,
}

impl Runner {
    /// Resolves the root once, which is what makes the path guard work under a
    /// linked folder such as /tmp on macOS.
    pub fn new(root: &str, cfg: &Config) -> Result<Runner, String> {
        let real = gostd::path::eval_symlinks(root)
            .map_err(|_| format!("open project {root}: no such folder, or it cannot be read"))?;
        let real = gostd::path::abs(&real)
            .map_err(|e| format!("resolve project {root}: {}", gostd::errno(&e)))?;
        let or = |value: Duration, default| if value.is_zero() { default } else { value };
        let timeout = or(cfg.command_timeout, Duration::from_secs(120));
        let limit = match cfg.output_limit_bytes {
            limit @ 1.. => limit,
            _ => 16384,
        };
        let shell = if cfg.shell.is_empty() {
            "/bin/sh"
        } else {
            &cfg.shell
        };
        Ok(Runner {
            root: real,
            shell: shell.to_owned(),
            timeout,
            max_timeout: (timeout * 4).max(Duration::from_secs(600)),
            output_limit: usize::try_from(limit).unwrap_or(usize::MAX),
            read_limit: 64 << 10,
            read_lines: 400,
            search_hits: cfg.search.max_hits,
            // The endpoint bills what it is asked for, and a result is cut to the
            // output limit after, so the ask never exceeds it.
            search_chars: cfg.search.max_chars.min(limit),
            search_timeout: or(cfg.search.timeout, config::DEFAULT_SEARCH_TIMEOUT),
            background_after: cfg.background_after,
            ..Runner::default()
        })
    }

    /// Sets the folder no tool may reach.
    pub fn hide(&mut self, dir: &str) {
        if let Ok(abs) = gostd::path::abs(dir) {
            self.hidden = path::real_path(&abs);
        }
    }

    /// Sets the folder cut-off output is saved to. It need not exist yet: the
    /// first command that needs it creates it.
    pub fn spill_to(&mut self, dir: &str) {
        if let Ok(abs) = gostd::path::abs(dir) {
            self.spill = path::real_path(&abs);
        }
    }
}

/// What the model is told. The output is already cut and, for bash, already
/// carries the exit code line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    pub output: String,
    pub exit_code: Option<i32>,
    pub truncated: bool,
    pub bytes: usize,
    /// What the transcript needs about the call that the output does not say.
    /// None where the tool has nothing to add.
    pub meta: Option<BTreeMap<String, Value>>,
    /// A picture sent to the model with the output.
    pub image: Option<Image>,
    /// Further pictures, from a tool that may return several.
    pub images: Vec<Image>,
}

impl Outcome {
    pub(crate) fn text(output: String) -> Self {
        Outcome {
            output,
            ..Outcome::default()
        }
    }
}
