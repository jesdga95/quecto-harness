# Quecto terminal UI

`quecto-harness tui` operates a running harness from a terminal or a tmux pane. It
speaks the same HTTP API and SSE stream as the web UI, reads nothing from disk
directly, and adds no TUI framework dependency beyond `golang.org/x/term`.

<p align="center">
  <img alt="Empty session screen with the Quecto emblem and centered composer" src="screenshots/tui-home.png" width="49%">
  <img alt="Active conversation with user cards, collapsed thoughts, markdown replies and context meter" src="screenshots/tui-chat.png" width="49%">
</p>

## Launch

Attach from any shell (if no harness server is running yet, `tui` starts one in the
background automatically with `--no-open` and writes its logs to `~/.quecto-harness/log/`):

```sh
quecto-harness tui [folder]
quecto-harness tui --session <id>
quecto-harness tui --home /path/to/state .
```

Passing a folder registers it on the project list if it is not already there and opens
its newest conversation.

Symlinking the binary as `quecto` makes bare `quecto` open the TUI in the current
folder:

```sh
ln -sf /path/to/quecto-harness /usr/local/bin/quecto
quecto        # opens the TUI in the current directory
quecto /repo  # opens the TUI in /repo
```

## Interface

- **Empty screen.** Displays the Quecto `{ }` half-block emblem, active agent, model,
  version and a centered composer. Custom ASCII art placed in
  `~/.quecto-harness/tui-banner.txt` replaces the default emblem.
- **Header and footer.** Shows the session title, session count, Git branch and dirty
  marker, live context meter (progress bar and percentage when `n_ctx` is known, or
  measured token count otherwise), MCP server status and permission policy.
- **Transcript.** Renders assistant replies as markdown (fenced code blocks, headings,
  lists, blockquotes, inline code and emphasis), formats tool calls into readable
  headers (`$ command`, `read path`, `edit path` with coloured diffs), collapses long
  thoughts and tool outputs (click or press `e` to expand) and keeps a scrollbar on
  the right edge.
- **Pinned permission and question dock.** Waiting permission, `ask_user_question` and
  `exit_plan_mode` cards stay pinned above the composer rather than scrolling away with
  the transcript, so you can scroll up through code or diffs before deciding. Question
  cards support multi-step questions, multi-select (`Space` to toggle) and an explicit
  `Type your own answer` option, keeping the composer locked against accidental sends
  until an option or custom answer mode is chosen.
- **Clean-install onboarding.** Launching `quecto-harness tui` against a fresh harness
  with no project or agent configured yet opens directly onto the home screen and guides
  you to `/project` and `/agent` without requiring a browser.
- **Inline slash menu and floating modals.** Typing `/` in the composer opens a
  live-filtered autocomplete menu directly above the input box. Centered dialogs
  (`Ctrl+X`, `Ctrl+S`, `Ctrl+G`, `/agent`, `/mcp`, `/settings`, `/context`, `/theme`)
  render over a dimmed backdrop with a drop shadow.

<p align="center">
  <img alt="Centered command palette modal over a dimmed backdrop" src="screenshots/tui-commands.png" width="49%">
  <img alt="Live theme preview modal switching to the basalt palette" src="screenshots/tui-themes.png" width="49%">
</p>

## Keybindings

### Composer

| Key | Action |
| --- | --- |
| `Enter` | Send message, run highlighted slash command, or confirm waiting card choice when input is empty |
| `Shift+Enter`, `Alt+Enter`, `Ctrl+J` | Insert a newline |
| `Left`, `Right`, `Home`, `End`, `Ctrl+A` | Move cursor inside input (or pick horizontal permission options when input is empty) |
| `Alt+Left`, `Alt+Right`, `Alt+B`, `Alt+F` | Move by word |
| `Backspace`, `Delete`, `Ctrl+W`, `Ctrl+U`, `Ctrl+K` | Edit input |
| `Up`, `Down` | Navigate slash menu, cycle prompt history at bottom, or scroll transcript |
| `PageUp`, `PageDown`, mouse wheel | Scroll transcript freely, including during waiting states |
| `Shift+Tab` | Toggle Execute and Plan modes |
| `Ctrl+X` | Open command palette |
| `Ctrl+S` | Open session switcher (open, rename with `r`, delete with `d`) |
| `Ctrl+G` | Open Git diff and working tree status viewer |
| `Ctrl+T`, `Down` (empty at bottom) | Open tabbed activity drawer (`Todos`, `Subagents`, `Shells`) |
| `Ctrl+V`, drag-and-drop | Paste clipboard image/file into local uploads or attach dropped files (`[Image N]` / `[File N]`) |
| `Ctrl+E` | Cycle reasoning effort (`auto`, `off`, `low`, `medium`, `high`, `xhigh`) when input is empty |
| `Ctrl+N` | Start a new session |
| `Ctrl+O` | Ask a thinking turn to answer now |
| `Ctrl+C` (twice) | Confirm and quit the TUI without clearing input or open options |
| `Esc` (twice while busy) | Confirm and stop the running turn (any other key continues) |
| `Esc` | Dismiss slash menu or notice, close modal, or enter browse mode when idle |

### Browse mode (after `Esc`)

| Key | Action |
| --- | --- |
| `j`, `k`, `Up`, `Down` | Scroll one row |
| `PageUp`, `PageDown`, `Ctrl+U`, `Ctrl+D` | Scroll half a page |
| `g`, `G`, `Home`, `End` | Jump to top or bottom (re-engages follow) |
| `e` or click card | Expand or fold long tool output or thoughts |
| `y`, `a`, `d` | Approve once, approve always, or deny a pending permission |
| `1`..`9` | Pick a numbered option on a pending question |
| `i`, `Enter` | Return to the composer |
| `q` | Quit the TUI (the harness server keeps running) |

## Slash commands

Type `/` in the composer to filter and run any command (`Tab` completes, `Enter`
executes):

| Command | Action |
| --- | --- |
| `/new`, `/sessions`, `/rename <title>` | Create, switch, rename or delete sessions |
| `/model`, `/agent` | Switch model (without autoloading) or manage agents |
| `/effort [level]` | Pick or set reasoning effort (`auto`, `off`, `low`, `medium`, `high`, `xhigh`) |
| `/plan`, `/execute`, `/mode` | Switch session work mode |
| `/perm`, `/allowlist` | Change permission policy (`ask`, `allowlist`, `full`) and remove allowlisted prefixes |
| `/tools` | Switch toolset preset (`full`, `minimal`, `readonly`) or toggle individual tools |
| `/mcp` | Add, edit, toggle, probe and delete MCP servers (`stdio` and `http`, with Env/Header editors) |
| `/settings` | Edit compaction threshold, shell, timeouts, output limit, max tool calls and subagent wait |
| `/diff`, `/git` | Open scrollable colourised Git diff and status viewer |
| `/context` | Inspect context usage, per-category token breakdown and set agent `max_context` (`m`) |
| `/ps` | Inspect output or stop background shell processes |
| `/memory` | View saved harness memory notes |
| `/project` | Switch or register a project folder |
| `/compact`, `/resend`, `/stop`, `/status` | Manage the active conversation and turn |
| `/theme [name]`, `/theme-export` | Live-preview themes or export a customisable JSON template |
| `/help`, `/quit` | Show keybindings or exit |

## Managing agents and MCP servers

Both `/agent` and `/mcp` support full create, edit, probe and delete flows directly
from the terminal:

- **Agents (`/agent`).** Press `Enter` to select an active agent, `e` to edit all
  fields (name, enabled, URL, API key, protocol, model, effort, `max_context`,
  `max_tokens`, sampling parameters, concurrency, description and instructions), `t`
  to probe the endpoint and list models without loading them, and `d` to delete.
  Stored API keys stay masked as `set (hidden)`.
- **MCP servers (`/mcp`).** Press `Enter` to toggle a server on or off, `e` to edit
  transport (`stdio` or `http`), command, arguments, working directory, URL,
  environment variables, HTTP headers, timeout, `read_only`, auto-allowed tools and
  disabled tools, `t` to probe the server and list every exposed tool, and `d` to
  remove it. Sensitive environment variables and headers are masked in list views.

## Themes and customisation

Eight 24-bit TrueColor themes ship built in:

`quecto` (default), `basalt`, `cyberdeck`, `ghost`, `amber-crt`, `tokyo-night`,
`synth-slate`, `catppuccin`.

Navigating `/theme` previews each palette live behind the modal. `Enter` writes the
selection to `~/.quecto-harness/tui-theme`; `Esc` reverts.

### Custom JSON themes

Drop any `.json` file into `~/.quecto-harness/themes/` to add or override a theme.
Run `/theme-export` to generate a complete starting template from the active theme:

```json
{
  "name": "custom-quecto",
  "description": "Custom palette",
  "edge": "#2dd4bf",
  "teal": "#0d9488",
  "vivid": "#5eead4",
  "mid": "#14b8a6",
  "muted": "#2e3b50",
  "warn": "#fcd34d",
  "red": "#f87171",
  "ok": "#48b878",
  "accent": "#2dd4bf",
  "text": "#f1f5f9",
  "subtle": "#94a3b8",
  "page": "#0b1120",
  "bg_code": "#121c22",
  "bg_think": "#11192b",
  "bg_user": "#103033",
  "bg_card": "#172235",
  "bg_modal": "#141d2e",
  "bg_select": "#10403c"
}
```

Any omitted field inherits its default value.

### Custom ASCII banner and global rules

- **`~/.quecto-harness/tui-banner.txt`:** plain text or Unicode block art shown on
  empty sessions in place of the default `{ }` emblem (up to 12 lines).
- **`~/.quecto-harness/AGENTS.md`:** global rules loaded into the system prompt for
  every project ahead of the repository's own `AGENTS.md` (same 256 KB cap).
