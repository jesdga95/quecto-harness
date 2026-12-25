//! Tools of MCP servers.

use crate::{Image, Outcome, Runner, truncate};
use mcp_types::Rendered;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub type McpCalling<'a> = Pin<Box<dyn Future<Output = Result<Rendered, String>> + Send + 'a>>;

/// Runs one tool on one MCP server for a project. The arguments are the call's
/// own text, and the fallback is the time limit of a server that states none.
pub trait McpCaller: Send + Sync {
    fn call<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        project: &'a str,
        server: &'a str,
        tool: &'a str,
        args: &'a str,
        fallback: Duration,
    ) -> McpCalling<'a>;
}

impl Runner {
    /// Runs a tool an MCP server offered this turn. A result the tool marked as
    /// failed carries the error flag.
    pub async fn call_mcp(
        &self,
        cancel: &CancellationToken,
        name: &str,
        args: &str,
    ) -> Result<Outcome, String> {
        let (Some(offered), Some(mcp)) = (self.mcp_tools.get(name), &self.mcp) else {
            return Err(format!(
                "no tool named {name}: no MCP server offers it this turn"
            ));
        };
        let (server, tool) = (&offered.server, &offered.tool);
        let found = mcp
            .call(cancel, &self.root, server, tool, args, self.timeout)
            .await?;
        let (output, truncated) = truncate(&found.text, self.output_limit);
        let mut meta = vec![
            ("server".to_owned(), server.clone().into()),
            ("tool".to_owned(), tool.clone().into()),
        ];
        if found.is_error {
            meta.push(("error".to_owned(), true.into()));
        }
        let images = found.images.into_iter().map(|image| Image {
            abs: String::new(),
            path: format!("{server} · {tool}"),
            mime: image.mime,
            bytes: image.data.len(),
            data: image.data,
        });
        Ok(Outcome {
            output,
            truncated,
            bytes: found.text.len(),
            meta: Some(meta.into_iter().collect()),
            images: images.collect(),
            ..Outcome::default()
        })
    }
}
