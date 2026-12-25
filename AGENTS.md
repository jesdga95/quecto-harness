# Working in this repo

## Replies

Answer in as few words as the question needs, and stop. A sentence or two, or
a short list. No preamble, no restating the question, no summary of work the
diff already shows. Technical detail comes when it is asked for.

This rule is about messages to the reader. The rest of this file is about text
that ends up in the repository.

## Prose

Comments, prompts, docs and commit messages state what is true and stop. Cut:

- Aphorisms, and closing flourishes on a sentence already finished.
- A point made once and then restated as a better image.
- Passages arguing that a design is good.
- Anything describing the agent or how it works.

Keep the register of a manual page.

No em dashes anywhere, least of all in user-facing copy. Restructure the sentence
instead.

## Casing

Anything a person reads starts with a capital letter. Buttons, labels,
headings, placeholders, dialog copy, toasts, terminal output, and the message
inside an error response. Sentence case, not title case: "Remove and delete",
not "Remove And Delete". There is no lowercase house style here.

Write the string that way. Do not add code that capitalises text on its way to
the screen.

Two exceptions, both because the reader is not a person. Tool results and
denials in `server/crates/tools` and `server/crates/perms` are read by the model. And an
error string that exists to be wrapped stays lowercase, since "open %s: Check
the permissions" reads wrong in the middle of a sentence.

## Comments

Comments are stateless. They explain what the code does and why it is that way,
for someone reading only this file.

- State a constraint, not where the constraint came from. No pointers to other
  files, to documents outside the code, to phases of work, or to earlier
  implementations.
- Two or three lines. A file or package header may run to five.
- If a comment needs more than that, the code needs a better name or a smaller
  function.

## Prompts

Text written to steer the model lives in `server/crates/prompts/src/text` as markdown, never as a
string literal in the code that sends it. That includes tool descriptions, so wording
can be read and rewritten in one place.

Each file is embedded by name, so a missing one fails the build rather than the turn.
What takes values is a template with a render function beside it; JSON schemas stay in
Rust, since they are structure rather than prose.

A prompt says what the tool does, what its arguments mean and when to reach for it.
No worked examples, no reasons a decision was made that way, nothing about the model
itself.

## The model endpoint

Naming a model in a query parameter with autoload on loads it on the remote machine, so
a passive read becomes a write. Every model-scoped request goes through the one helper in
the llama.cpp backend, which takes the choice as an argument so that each caller states which
it is asking for. `prepare` is the only one that asks to load, and it runs inside the turn
a message starts. Nothing else in the harness loads a model: picking one from the list and
opening a session both send nothing.

A protocol is one file in `server/crates/llm/src/protocols` that registers itself, and
nothing outside that file names it. The rest of the `llm` crate holds the types, the
transport and the registry. Fields a server does not define do not leave its own file:
llama.cpp's `/props`, its reasoning budget and its template arguments belong to the
llama.cpp protocol, and a request built for one server is never sent to another. What a
protocol cannot say is left unknown rather than filled in with a plausible value.

## Dependencies

A new dependency has to do something the standard library and the crates already here
cannot. Each direct one has a line in `docs/dependencies.md` saying what that is, and is
pinned by the lock files. No JavaScript engine, and no web view except the one that shows
HTML artifacts. No code from Zed's own crates, which are GPL; GPUI and `gpui-base` are
Apache-2.0.

`gpui/` is GPUI 0.3.0 with the changes listed in `gpui/PATCHES.md`. A change there goes on
that list.

## Tests

Critical core code gets a test. Critical means the protocol, the session log,
credential checks, and anything that parses a response from the model endpoint.

Better than a unit test is one that exercises a running instance. The endpoint
lies in ways a fixture written from documentation will not reproduce, so capture
fixtures from real responses. Behaviour that only appears in a live process gets
checked against one: startup refusals, signal handling, crash recovery, and limits
that must report themselves without dropping a connection.

- `app/crates/day/run [part...]` uses the whole app against a real server and a scripted
  model. Parts run at once with `--jobs`.
- `cargo run -p conformance -- check` in `server/` compares the server's API, model
  requests and files with the recordings in `conformance/`.
- `tools/mock-mcp` is an MCP server for trying tools by hand.

A test never uses `~/.quecto-harness`: set `QUECTO_HARNESS_HOME` to a new temporary folder.
It never sends a request to a real model endpoint.

Run `make check` and `make test` before committing.

## Build

```sh
make app     # the app and its DMG, in target/bundle
make test
make check
```

`app/` and `server/` are separate cargo workspaces. `tools/cargo` takes cargo's arguments
and allows two builds at a time.

## Speed

Scrolling holds 120 fps. Nothing on the scroll path parses, highlights, lays out unchanged
text, reads a file or decodes an image. Do that work once, off the main thread, and keep
the result. Rows outside the view are not built.

## Style

rustfmt and clippy clean. Errors say what failed and what the caller can do about it, in
plain sentences.

Every field decoded from the model endpoint is optional and every shape is a
guess. Treat a missing field as missing rather than as a zero value, and never let
one malformed response take down more than the request it arrived on.

Nothing is written into a project folder. Configuration, the allowlist and sessions
live under `~/.quecto-harness`.
