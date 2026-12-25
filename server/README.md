# Server

A cargo workspace. The binary is `crates/quecto-harness`.

## Engine and HTTP server

`crates/engine-api` holds what the two share. The engine implements its `Engine`
trait and `routines::Runner`; the HTTP server calls only those.

- `Publisher` takes the engine's events. The HTTP server's `Hub` implements it,
  numbering each session's frames.
- `McpServers` is the engine's tool caller. `mcp::Manager` implements it and
  `tools::McpCaller`.
- `Error` carries a class, which decides the status of the response.

`Engine`'s synchronous methods block, so they are called off runtime workers. The
runtime is multi-threaded.

## Order in the binary

The locks on the state directory and on the sessions directory come first, then
the stores, the listener, the hub, the permission broker, the engine, the MCP
manager and the routines. On SIGINT, SIGTERM or SIGHUP, probes, dialogs and reads are
called off (a second signal ends the process at once) and running turns are cancelled and
given 3 seconds, within which the end of each background command is saved. Then the
MCP servers are closed while open connections get 3 seconds, so a stop takes
7 seconds at most.

A turn runs on a thread of its own and reaches async work through the runtime's
handle, so disk and process work stays off the runtime's workers.

## Listening

Only loopback addresses are served. `--listen` and `config.json` are refused
otherwise.

## Build and test

```sh
cargo test --manifest-path server/Cargo.toml --workspace
```
