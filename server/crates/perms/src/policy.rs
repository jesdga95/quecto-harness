use crate::{Action, Broker};
use config::Mode;
use gostd::path;

impl Broker {
    /// Applies the static policy. It never waits and never asks. Full mode is
    /// answered before the tool name is read, so nothing about the call changes
    /// the answer. `outside` says the call's path lands outside the project.
    pub fn evaluate(
        &self,
        project: &str,
        tool: &str,
        command: &str,
        path: &str,
        outside: bool,
        mode: &Mode,
    ) -> Action {
        if *mode == Mode::Full {
            return Action::Allow;
        }
        let auto = *mode == Mode::Allowlist;
        let allowed = if mcp_types::is_wire(tool) {
            // What an MCP tool does is the server's business, so it is shown
            // before it runs unless the user put it on the server's allow list.
            auto && self.cfg.mcp_allows(tool)
        } else {
            match tool {
                "read" | "read_image" | "grep" => !outside,
                // These change nothing on the machine, or put a card of their own
                // to the user, and an agent they reach draws its own cards.
                "processes" | "todo_write" | "write_plan" | "ask_user_question"
                | "exit_plan_mode" | "subagent" | "send_message" => true,
                // A file under .git can run code: a hook, or a config that names a
                // program git starts.
                "write" | "edit" => auto && !outside && !under_git(project, path),
                // The query leaves the machine and the call is billed. The
                // allowlist holds shell prefixes and says nothing about a query.
                "web_search" => auto,
                "bash" => {
                    auto && !has_operator(command)
                        && self.cfg.allow_match(project, command).is_some()
                }
                _ => false,
            }
        };
        if allowed {
            Action::Allow
        } else {
            Action::Prompt
        }
    }
}

/// Whether a path, before or after its links are followed, passes through a
/// folder that is named .git, or that is the same folder as the .git beside it.
fn under_git(project: &str, path: &str) -> bool {
    if gostd::trim(path).is_empty() {
        return false;
    }
    let path = if path::is_abs(path) {
        path::clean(path)
    } else {
        path::join(&[project, path])
    };
    let parent =
        path::eval_symlinks(&path::dir(&path)).map(|dir| path::join(&[&dir, path::base(&path)]));
    [Some(path::resolve_existing(&path)), parent.ok(), Some(path)]
        .into_iter()
        .flatten()
        .any(|p| passes_git(&p))
}

fn passes_git(path: &str) -> bool {
    // The name in another case makes the same folder on macOS, also where there
    // is none yet.
    let named = |part: &str| {
        part == ".git" || (cfg!(target_os = "macos") && part.eq_ignore_ascii_case(".git"))
    };
    path.split('/').any(named)
        || std::path::Path::new(path).ancestors().any(|folder| {
            let beside = folder.parent().and_then(|p| path::identity(p.join(".git")));
            beside.is_some() && beside == path::identity(folder)
        })
}

/// The shell characters that let one approved command start another, or escape
/// the process group the timeout relies on.
const OPERATORS: [&str; 9] = [";", "&", "|", ">", "<", "`", "$(", "\n", "\r"];

fn has_operator(command: &str) -> bool {
    OPERATORS.iter().any(|op| command.contains(op))
}

/// The first two words of a command.
pub fn default_prefix(command: &str) -> String {
    let words = gostd::fields(command);
    words.splitn(3, ' ').take(2).collect::<Vec<_>>().join(" ")
}

/// What the model is told about a refused call.
pub fn denial_content(reason: &str) -> String {
    prompts::denial(reason)
}
