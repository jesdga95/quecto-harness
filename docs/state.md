# State store

`state::Store` (`app/crates/state`) is a `Clone` GPUI global holding every entity and
action. Build it with `Store::new(client, prefs_path, cx)`, then call `init`. An action
changes what it can at once, calls the server, and puts the change back on a refusal.
`replace` moves the screen's place from an old store to a new one after a reconnect.

## Entities

| field | type | holds |
| ----- | ---- | ----- |
| `app` | `AppData` | config, agents, projects, sessions, models, MCP servers, routines, feed (`states`, `running`, `finished`), error bar, open dialogs |
| `session` | `SessionData` | the open conversation: `items`, queue (`steers`, `editing`, `edit_text`), todos, plan, mode, effort, status, usage, `runs` |
| `dock` | `DockData` | panel, section, tabs, files read |
| `git` | `GitData` | git status and the commit message |
| `procs` | `ProcData` | background processes and their output |
| `runs` | `RunsData` | the one subagent run being followed |
| `toasts`, `confirm`, `quotes` | | toasts, the pending confirmation, quoted passages |
| `prefs` | `Prefs` | theme, folded and expanded projects |

## Events

The `session` entity emits `SessionChanged`:

- `Reset`: the log was replaced. Redraw every row.
- `Updated(Rows { added, changed, removed })`: item ids. Redraw only these. Added rows are
  at the end, in order. A turn holding one may need its fold line redrawn.

Status, usage, todos and the other fields of `session` only notify the entity. Stream
events are applied at most once a frame.

## Actions

| area | methods |
| ---- | ------- |
| sessions | `select_project`, `select_session`, `new_session`, `clear_session`, `delete_session`, `reload_sessions` |
| projects | `pick_and_add_project`, `add_project`, `remove_project`, `reorder_projects` |
| turn | `send`, `resend`, `stop`, `compact`, `answer_now`, `decide`, `answer`, `remove_allowed` |
| queue | `edit_steer`, `set_edit_text`, `save_steer_edit`, `cancel_steer_edit`, `delete_steer`, `send_steer_now` |
| choices | `set_work_mode`, `set_effort`, `set_perm_mode`, `set_active_agent` |
| dock | `show_section`, `toggle_section`, `close_panel`, `show_artifact`, `close_tab`, `open_attachment`, `browse`, `open_file`, `open_link`, `load_file`, `artifacts` |
| git, processes, runs | `load_git`, `git_action`, `load_processes`, `stop_process`, `shell_action`, `load_process_output`, `show_processes`, `open_run` |
| other | `toast`, `dismiss_toast`, `ask`, `answer_confirm`, `set_theme`, `toggle_folded`, `toggle_expanded`, `load_mcp`, `load_tool_debug` |

`send` on the empty screen creates the session. Messages sent before the first is accepted
wait for it and go to the same session. `editing` and `edit_text` outlast opening another
session; a new session clears them.

`git_action` returns a `Task`: detach or await it, since dropping it cancels.

### Actions that answer

These return `Reply<T>`, a oneshot receiver of `Result<T, String>` carrying the error text.
Dropping it cancels nothing.

- Saves: `save_config`, `save_search`, `save_agent`, `add_agent`, `remove_agent`,
  `save_mcp`, `save_routine` (answers the id), `delete_routine`, `run_routine`,
  `rename_session`, `save_memory`
- Reads: `load_memory`, `probe_agent`, `probe_search`, `probe_mcp`
- Files: `pick_attachments`, `find_files`, `paste_file` (answers the path), `picked_bytes`,
  `file_action`

## Derived values

| function | gives |
| -------- | ----- |
| `derived::needs_you`, `is_working`, `has_background` | sidebar markers |
| `derived::reply_text` | the copy text of a reply |
| `derived::unanswered` | notice rows that sit open |
| `derived::now_step` | name and description on a live fold |
| `derived::wait_turn`, `waited_seconds`, `wait_clock` | the row shown while waiting for the model |
| `derived::run_starts_open` | whether a run of steps starts open |
| `derived::session_attachments` | attachments by message |
| `derived::{temperature,top_p,top_k,repeat_penalty}_steps`, `step_index` | sampling sliders |
| `turns::turns`, `fold_label`, `run_label`, `run_names`, `is_long`, `pending` | turn folds |
| `steps::step_name`, `step_desc` | a step row |
| `SessionData::context_use`, `turn_stats`, `can_resend`, `blocking_permission`, `pending_question` | composer and header |

The modules `files`, `format`, `patch`, `proc`, `question`, `quote`, `search`,
`attachments`, `artifacts`, `notices` and `keys` are helpers for the screens.

## Dialog rules

In `drafts`:

- Patches: `agent_patch`, `config_patch`, `mcp_record`, `routine_draft`.
- Number fields: `clamped(text, range)` is what typing saves, and `in_range` says whether
  the text may stay on leaving the field. Ranges are the module's constants. `parse_int`
  alone serves optional counts, where `None` clears the field.
- `compact_at`, and `memory_bytes` against `MEMORY_LIMIT`.
- `MAX_DESCRIPTION` and `MAX_INSTRUCTIONS` cap their inputs.
- MCP: `parse_pairs` (`=` for environment, `:` for headers), `parse_lines`,
  `pasted_servers`, `can_save_mcp`.
- `can_save_routine`, `new_agent_name`, `copy_name`.

Trim names, addresses and other one-line text before saving. Keys are saved as typed.
