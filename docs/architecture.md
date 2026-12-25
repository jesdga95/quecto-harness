# Quecto Harness: architecture

A coding agent for model servers the user names. The interface is a native macOS app in
Rust on GPUI. The agent runs in a separate server process, also Rust, which the app starts
and talks to over HTTP and server-sent events on the loopback interface.

Related pages: [state store](state.md), [dependencies](dependencies.md),
[scenario format](scenarios.md), [server notes](../server/README.md),
[GPUI patches](../gpui/PATCHES.md).

## Processes

```
quecto-harness-app  --HTTP and SSE, 127.0.0.1-->  quecto-harness  --HTTP-->  model server
   (app/, GPUI)                                      (server/)      --stdio or HTTP-->  MCP servers
```

The server owns sessions, configuration, tools and every connection to a model server. The
app holds no state of record beyond its own preferences. A server started on its own
keeps running without the app.

## Layout

| path           | contents                                                        |
| -------------- | --------------------------------------------------------------- |
| `app/`         | the app, a Cargo workspace                                      |
| `server/`      | the server, a separate Cargo workspace                          |
| `protocol/`    | the HTTP API's types, used by both                              |
| `parity/`      | screen capture, capture comparison and the scroll test          |
| `gpui/`        | GPUI 0.3.0 with patches, substituted through `[patch.crates-io]`|
| `vendor/`      | a patched `fancy-regex`                                         |
| `conformance/` | recorded server behaviour                                       |
| `tools/`       | build, bundle, locking and mock server scripts                  |

### Server crates

| crate            | responsibility                                                 |
| ---------------- | -------------------------------------------------------------- |
| `quecto-harness` | the binary: commands, start and stop order                     |
| `http`           | the HTTP and SSE transport                                     |
| `engine-api`     | the trait, events and types between `http` and `agent`         |
| `agent`          | sessions, turns, compaction, subagents, plan mode, processes   |
| `llm`            | model protocols and the event stream reader                    |
| `tools`          | runs tool calls                                                |
| `perms`          | decides whether a call may run                                 |
| `prompts`        | every string sent to a model                                   |
| `config`         | the state directory, configuration, allowlist and memory       |
| `store`          | session files, attachments and pasted files                    |
| `mcp`, `mcp-types` | the MCP client and server manager                            |
| `search`         | web search providers (Exa)                                     |
| `routines`       | scheduled prompts                                              |
| `service`        | the launchd or systemd unit                                    |
| `git`            | repository reads and writes through the `git` binary           |
| `diff`           | line hunks between two versions of a file                      |
| `gohttp`         | the outgoing HTTP/1.1 client                                   |
| `gojson`         | the JSON writer, with a fixed escaping and number format       |
| `gostd`          | lenient JSON reading, times, paths, quoting and ids            |
| `conformance`    | replays and checks the recordings                              |

### App crates

| crate            | responsibility                                                 |
| ---------------- | -------------------------------------------------------------- |
| `app`            | the binary: assembles every screen into one window             |
| `shell`          | single instance, server process, menus, window, crash report   |
| `root`           | the window frame and where each screen goes                    |
| `client`         | endpoints, event streams and transcript logic, with no UI      |
| `state`          | the store: entities, actions, derived values                   |
| `nav`            | sidebar, header, empty screen, first-run setup                 |
| `transcript`     | the message list, turn folds, turn footer                      |
| `steps`, `cards` | rows of an opened turn; permission, question and plan cards    |
| `composer`       | the message box, queue, attachments and per-turn controls      |
| `dock`, `panels`, `git` | the side panel and its sections                         |
| `settings`       | settings, agents, MCP and routine dialogs                      |
| `text`, `text-md`, `text-highlight`, `code` | markdown, math, code and diffs      |
| `media`          | HTML pages, PDF, video and drawings                            |
| `theme`, `ui`, `glow` | tokens, controls and the background light                 |
| `testkit`, `day` | test support and the whole-app test                            |

## Server

### Commands, start and stop

`quecto-harness` serves. The commands are `serve`, `open`,
`service install|uninstall|status` and `version`; the flags are `--listen`, `--home` and
`--no-open`.

The order at start is: lock the state directory and the sessions directory, open the
stores, load or mint the token, bind the port, build the hub, permission broker, engine,
MCP manager and routines, then write and print the URL. The port is bound before anything
is printed. Only loopback addresses are accepted. On macOS the server then opens the app
unless given `--no-open`.

On SIGINT, SIGTERM or SIGHUP, running turns are cancelled and given 3 s, then MCP servers
and connections are closed. A second signal ends the process at once. The token stays on
disk across restarts; deleting the file rotates it.

`service install` writes a launchd agent or a systemd user unit and starts it. `status`
exits 0 when running, 3 when installed and stopped, and 4 when not installed.

### State directory and configuration

The directory is `~/.quecto-harness`, or `$QUECTO_HARNESS_HOME`. Nothing is written into a
project folder by the harness itself.

| entry                         | holds                                           |
| ----------------------------- | ----------------------------------------------- |
| `config.json`                 | agents, projects and global settings            |
| `allowlist.json`              | allowed command prefixes by project             |
| `mcp.json`, `mcp/`            | MCP servers, cached tool lists                  |
| `memory.md`                   | saved notes, one a line, at most 4096 bytes     |
| `routines.json`               | scheduled prompts                               |
| `sessions/`, `files/`, `uploads/` | sessions, attachments, pasted files         |
| `log/`, `token`, `url`        | logs, the session token, the address to open    |

A missing field takes its default. A value out of range is replaced by the default with a
note, shown at start and in the app, and does not stop startup. Files are replaced
atomically. A first run writes complete `config.json` and `allowlist.json` files.

An **agent** is one model server and how to ask it: address, key, protocol, model, effort,
sampling, context override, concurrency, description, instructions and the agents it may
hand work to. Its id is generated, so a rename changes nothing else. Permission mode,
toolset, compaction threshold, shell, timeouts, limits, search and projects are global.

### Model protocols

`llm::Backend` has `detect`, `models`, `prepare`, `props`, `chat` and `answer_now`. Each
protocol is one file in `llm/src/protocols` that registers itself with `inventory`. The
agent names its protocol; none is detected.

| name        | server                                                               |
| ----------- | -------------------------------------------------------------------- |
| `llamacpp`  | llama.cpp, one model or a router. The default                        |
| `basalt`    | Basalt: llama.cpp's protocol, plus feature flags and `answer_now`    |
| `chat`      | OpenAI-compatible chat completions                                   |
| `responses` | OpenAI Responses                                                     |
| `anthropic` | Anthropic Messages                                                   |

- **Loading a model.** On a llama.cpp router, reading a model with autoload on loads it.
  Every properties read states `autoload` explicitly, and `prepare`, called inside a turn,
  is the only one that asks to load. Picking a model or opening a session loads nothing.
- **Effort** is translated by each protocol. llama.cpp sends `reasoning_effort` where the
  chat template supports it and a `reasoning_budget` otherwise; `off` also sends
  `enable_thinking: false`.
- **Clients** are pooled by address, key and protocol. There is no limit on the length of
  a reply. A stream is abandoned after 5 minutes without output, or 90 s once output has
  started.
- **Streams** are read as server-sent events with a 1 MiB frame limit. A frame that cannot
  be read is counted and skipped. A reply that is not an event stream is read whole.
- What a server does not report stays unknown rather than zero.

### Prompts

Every string sent to a model is a markdown file under `prompts/src/text`, embedded by name,
so a missing file fails the build. Templates have a render function; tool JSON schemas are
in `tools/src/schemas.rs`.

The system prompt is rendered for each request and not stored. It holds the project, OS,
date, tool names, the agents that can be handed work, the project's `AGENTS.md`, saved
notes and the agent's instructions. Inserted values are never parsed as template text. The
prompt and tool list are the same in plan and execute mode, so a mode switch keeps the
model server's prompt cache; plan mode's rules travel with the first message sent in it.

### Tools

| tool | effect |
| ---- | ------ |
| `read`, `read_image`, `grep` | read files, images and search |
| `write`, `edit` | replace or change a file atomically |
| `bash`, `processes` | run a shell command; list and stop background ones |
| `web_search` | query the configured provider |
| `remember`, `schedule` | save a note; propose a routine |
| `todo_write`, `write_plan`, `exit_plan_mode` | keep steps; write and submit a plan |
| `ask_user_question`, `subagent`, `send_message` | ask the user; hand work on; message an agent |

- **Toolsets** are `full`, `minimal`, `readonly` and `custom`. A session keeps the one it
  was created with. Plan mode refuses `write` and `edit`.
- **MCP tools** are sent as `mcp__<server>__<tool>` after the built-in ones, in the `full`
  and `custom` toolsets.
- **Read before write.** `write` and `edit` refuse an existing file the session has not
  read, or one that changed since.
- **Paths** are resolved through symlinks. No tool reaches the state directory, except to
  read the saved output of the session's own commands. A path outside the project is
  allowed subject to the permission mode.
- **bash** starts a new shell in its own process group for each call. After
  `background_after_s` (30 by default) a command still running moves to the background.
  Output over the limit is cut to head and tail, with the whole saved under the session.
- **Unknown argument fields** are accepted.

### Permissions

`perms::Broker` evaluates the policy, and where a card is needed holds the turn until the
user answers or the turn is cancelled. It runs nothing.

| call | `ask` | `allowlist` | `full` |
| ---- | ----- | ----------- | ------ |
| `read`, `read_image`, `grep` inside the project | runs | runs | runs |
| the same, outside the project | asks | asks | runs |
| `processes`, `todo_write`, `write_plan`, `exit_plan_mode`, `ask_user_question`, `subagent`, `send_message` | runs | runs | runs |
| `write`, `edit` inside the project and not under `.git` | asks | runs | runs |
| `web_search` | asks | runs | runs |
| `bash` | asks | runs if a saved prefix matches and it has no shell operator | runs |
| MCP tool | asks | runs if on the server's `allow` list | runs |
| anything else | asks | asks | runs |

"Allow always" saves a command prefix for the project, or adds an MCP tool to its server's
`allow` list, before the call runs. A denial is returned to the model as the call's result,
with the user's reason, and the turn continues.

### Agent loop

The engine holds one live object per session. A turn runs on a thread of its own and moves
through `preflight`, `streaming`, `deciding`, `executing` and `final`, with `loading`,
`compacting`, `stopped` and `failed` as branches.

- **Turn start.** The agent, settings and model capabilities are fixed for the turn.
- **Steps.** Each step takes queued messages, compacts if needed, streams a reply and runs
  its calls in order. Consecutive read-only calls that need no card run at the same time.
- **Limits.** `max_tool_calls` (50 by default, 0 for none) bounds a turn; further calls are
  refused. Repeated identical calls get a note in their result.
- **Queued messages** join the running turn at the next step. "Send now" cuts the reply
  being streamed; it does not interrupt a running command.
- **Retries.** Server errors, a loading or unreachable server, rate limits and empty
  replies are retried after 0.5, 1, 2, 4 and 8 s. A stall is not retried. A reply that
  fails or is stopped part way is kept, marked interrupted.
- **Compaction** runs when the context passes `compact_at` of the window (0.8 by default),
  when the server refuses a request as too long, or on request. The latest messages,
  up to a tenth of the history and 16,000 characters, are kept word for word. Older ones
  are replaced by a summary in what the model sees, and stay in the transcript. With no
  known window nothing compacts automatically. If the request for the summary is itself
  refused as too long, its longest tool results are cut until it fits.
- **Plan mode.** The model writes a draft with `write_plan` and submits it with
  `exit_plan_mode`. Approval starts execution in the same turn. A turn that ends with
  steps left is sent back to them, within limits.
- **Subagents** are sessions on another agent. A call waits for the result or returns at
  once, and the result then arrives as a message. A subagent cannot launch another or ask
  the user. Its permission cards appear in the launcher's conversation.
- **Background commands** publish their output and report their end to the conversation,
  at most 8 running per session.
- **Titles** are asked of the model from the first message, before the first reply.
- **Usage** is recorded on the entry each model call produced. Turn totals are sums of
  those records, and calls that reported nothing are counted as such.
- **Routines** start a conversation daily, on weekdays, weekly or once, in the permission
  mode the routine names.

Messages already sent to a model are not rewritten; later requests append to them.

### Session log

One JSON file per session, mode `0600`, holding the header (project, agent, model, modes,
title, plan, todos, context size) and the entries. An entry is a `user`, `assistant`,
`tool`, `compaction` or `status` row with `in_context` and `visible` flags: the first
decides what the model receives, the second what the app shows. An error that ends a turn is
a `status` row with `error` in its `meta`.

The file is written after each step and flushed to disk when a turn ends and before a call
that can change something runs. While a turn runs, a `.partial` file beside it holds the reply
streamed so far, written twice a second and removed when the turn ends. On reload, calls left
unanswered are closed as "not run", or "outcome unknown" if they had started. A file that
does not parse is named and skipped.

### HTTP API

Every `/api/` request needs the token, as a `Bearer` header, the `qh` cookie or a `token`
query parameter. Requests with a foreign `Host`, a foreign `Origin` or a cross-site
`Sec-Fetch-Site` are refused. `/` returns plain text; the server has no web pages. Types
are in `protocol/`, and routes in `http/src/routes`.

| group | paths |
| ----- | ----- |
| state and settings | `state`, `config`, `search`, `models`, `tools`, `memory` |
| agents and projects | `agents`, `projects`, `allowlist`, `routines`, `mcp` |
| sessions | `sessions`, and under one: `message`, `resend`, `stop`, `compact`, `answer-now`, `steers`, `mode`, `effort`, `permissions`, `processes` |
| files and git | `fs/pick`, `fs/paste`, `files`, `sessions/{id}/file` and `dir`, `git` |
| answers | `permissions/{id}`, `questions/{id}` |
| streams | `events?session=&from=`, `events/sessions` |

A session stream carries numbered frames named by type: `status`, `delta`, `reasoning`,
`tool_call`, `tool_start`, `tool_output`, `permission`, `question`, `usage`, `compacted`,
`queued`, `done`, `error` and others listed in `protocol/src/event.rs`. Streamed text is
gathered for 50 ms per frame. The server replays up to 512 frames after `from` or
`Last-Event-ID`; a reader further behind gets `resync` and reads the session again. The
second stream carries the state of every session.

### MCP

The client speaks JSON-RPC over stdio or Streamable HTTP, for tools only. It declares no
client capabilities and answers `ping` alone. `mcp.json` uses the `mcpServers` shape with
`enabled`, `timeout_s`, `read_only`, `allow` and `disabled_tools` added.

A server starts when a turn first needs it, once per project if its command line or
environment names `{project}`. A failed server is restarted with a backoff. The last tool
list is cached, so a server that is down does not change the prompt. Plan mode runs a
server's tools only when the user marked it `read_only`; the server's own hints are not
read.

## App

### Shell and server process

The app is single instance per state directory; a second launch raises the first window.
At start it reads the `url` file and attaches to a server that answers. Otherwise it starts
the bundled binary with `--no-open`, on a free port unless `config.json` names a
non-default address, with the login shell's environment.

The window opens before the server is up. The loading screen stays from then until the
server's state has arrived, and the page fades in over it.

A server the app started is sent SIGTERM when the app quits, and a small shell guard does
the same if the app dies. A server found already running is left alone. If the server is
lost, the app offers to restart it, and rebuilds the screen around the new connection while
keeping drafts. A panic is written to `log/` and reported by a second process. App Nap is
held off while any session is working.

`desktop.json` holds theme and zoom, `window.json` the window's place, `app.json` the
store's preferences, and `drafts.json` the messages not sent yet. A build from `tools/bundle` is "Quecto Harness" using
`~/.quecto-harness`; a plain `cargo` build is "Quecto Harness Dev" using
`~/.quecto-harness-dev`.

### Store and events

`client` sends each request and reads each stream on its own thread and needs no async
runtime. `Transport` is implemented by HTTP and by a scripted mock. A stream reconnects
after 3 s, resuming from its last frame number.

`state::Store` is a GPUI global holding every entity and action. Actions update the screen
at once and undo it if the server refuses. Events are applied at most once a frame, and
screens redraw only the rows named as changed. See [state.md](state.md).

### Transcript and text

`transcript` draws a virtual list that builds only the rows in view and keeps its place
when heights above change. It follows a streaming reply while the reader is at the end. A
turn's steps fold under one line.

`text-md` parses markdown and TeX and never fails on half-written input. `text` lays it
out, off the main thread for whole replies, with selection that copies plain text and HTML,
and reveals streamed text word by word. `text-highlight` colours code with `syntect`.
`code` draws diffs, numbered files and terminal cards, shaping only visible lines.

### Media

GPUI draws everything except what `media` handles. Model-written HTML runs in a
`WKWebView` with no network, no persistent storage, no message handler to the app and no
navigation; scripts run only once the source is complete, and a page over 1 GiB of memory
is stopped. SVG drawings are reduced to an allowlist and rasterised with `resvg`. PDF uses
PDFKit and video uses AVKit.

### Theme

`theme` holds the colour tokens, light, dark and system schemes, plan mode's accent, fonts
and zoom. Sizes are written in CSS-style pixels through `theme::u`, which applies the zoom.
The interface font is Poppins; code uses SF Mono, or Menlo. Reduced motion follows the
system setting.

## Build and test

```sh
make app     # tools/bundle: release app, server and DMG in target/bundle
make test    # server tests, app tests, then the whole-app test
make check   # rustfmt and clippy for both workspaces
```

`tools/cargo` runs cargo through a limited number of build slots.

- **Server.** Unit tests per crate. `llm`, `agent` and `http` run against scripted model
  servers on the loopback interface; `prompts` compares rendered text with stored output.
  Tests of the built binary under signals run only when asked for.
- **Conformance.** `cargo run -p conformance -- check`, in `server/`, runs a server
  against the recordings in `conformance/` and reports differences.
- **App.** Unit and headless window tests per crate. `client` loads every
  [scenario](scenarios.md).
- **Whole app.** `app/crates/day/run` drives the assembled app, without a visible window,
  against a real server with a temporary home and a scripted model, and compares the screen
  with the server's answer and the session file.
- **Captures.** The `parity` examples draw scenarios headlessly and compare the images
  with reference captures.
- **Mock MCP server.** `tools/mock-mcp http --token test` or `tools/mock-mcp stdio`
  offers tools that fail, stall, flood, crash and change, and logs protocol breaches.

Behaviour of a real model server is checked against a running one; fixtures are captured
from real responses.

## Decisions

| topic | decision |
| ----- | -------- |
| Processes | The agent is a server process apart from the app, on loopback only |
| Protocol choice | Named per agent, never detected |
| Model loading | Only a turn loads a model |
| Prompt cache | Mode switches, retries and compaction do not rewrite what was sent |
| Active agent | Changing it moves every conversation; a subagent keeps its own |
| Unknown context size | Zero, and nothing compacts against it |
| Parallel work | Read-only calls and subagents; other calls run one at a time |
| Concurrent sessions | Not serialised by the harness |
| Stop | Cancels the request and the command; it cannot recall work the model server began |
| Shell operators | `;`, `&`, `\|`, `<`, `>`, backtick, `$(` and newlines always need a card outside `full` |
| Tool arguments | Stored whole |
| Project folders | No harness files are written there |
