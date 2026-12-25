# Direct dependencies

External crates named in the `Cargo.toml` files of `app/`, `server/`, `protocol/` and
`parity/`. Crates of this repository are omitted, as are the dependencies of `gpui/`.

## Shared

- `serde` 1 (MIT or Apache-2.0): derived serialisation.
- `serde_json` 1 (MIT or Apache-2.0): JSON.
- `anyhow` 1 (MIT or Apache-2.0), app: error context.
- `tokio` 1 (MIT), server: the async runtime, processes, sockets and signals.
- `tokio-util` 0.7 (MIT), server: cancellation tokens and task tracking.
- `libc` 0.2 (MIT or Apache-2.0): signals, process groups and file locks.
- `futures` 0.3 (MIT or Apache-2.0), app: channels and streams that run on any executor.
- `jiff` 0.2 (Unlicense or MIT): time zones and local times, for routines and displayed times.
- `base64` 0.23 (MIT or Apache-2.0), server: tokens, credentials, pasted files and data URIs.

## Interface

- `gpui` 0.3.0 (Apache-2.0, patched): the UI framework.
- `gpui_platform` 0.3.0 (Apache-2.0, patched): windows, the text system and headless rendering.
- `gpui-base` 1.1.0 (Apache-2.0): text input, selection and scrollbars.

## Text

- `comrak` 1.4.0 (BSD-2-Clause): CommonMark and GFM parsing.
- `syntect` 5.3.0 (MIT): grammar-based code colouring, on the pure Rust regex engine.
- `two-face` 0.5.3 (MIT or Apache-2.0): grammars `syntect` does not bundle.
- `ratex-parser`, `ratex-layout`, `ratex-types` 0.1.16 (MIT): TeX parsing and layout.
- `ratex-katex-fonts` 0.1.16 (MIT, fonts under OFL): the faces formulas are drawn in.
- `unicode-linebreak` 0.1.5 (Apache-2.0): line break opportunities.
- `unicode-segmentation` 1.12 (MIT or Apache-2.0): grapheme and word boundaries.

## macOS

- `objc2` 0.6 and `block2` 0.6 (MIT): Objective-C classes and blocks.
- `objc2-foundation` 0.3 (MIT): Foundation types.
- `objc2-app-kit` 0.3 (Zlib, Apache-2.0 or MIT): the pasteboard, spelling checker,
  reduce-motion setting and views.
- `objc2-web-kit` 0.3 (Zlib, Apache-2.0 or MIT): the web view for HTML pages.
- `objc2-pdf-kit` 0.3 (Zlib, Apache-2.0 or MIT): PDF display.
- `objc2-av-foundation`, `objc2-av-kit` 0.3 (Zlib, Apache-2.0 or MIT): video.
- `objc2-core-foundation`, `objc2-core-graphics`, `objc2-core-media` 0.3 (Zlib, Apache-2.0
  or MIT): bitmaps and media times.

## Images and drawings

- `html5ever` 0.40, `markup5ever_rcdom` 0.40.1 (MIT or Apache-2.0): lenient parsing of
  drawings before they are sanitised.
- `resvg` 0.49 (Apache-2.0 or MIT): SVG rasterising.
- `image` 0.25 (MIT or Apache-2.0): frame buffers, and PNG captures in tests.
- `smallvec` 1 (MIT or Apache-2.0): the frame list `gpui::RenderImage` takes.
- `png` 0.18 (MIT or Apache-2.0, optional): gallery screenshots.

## Server

- `hyper` 1 (MIT): HTTP/1.1, both sides.
- `hyper-util` 0.1 (MIT): connection pooling and proxy handshakes.
- `http-body-util` 0.1 (MIT): reading bodies frame by frame.
- `tower-service` 0.3 (MIT): the connector trait `hyper-util` takes.
- `tokio-rustls` 0.26 (MIT or Apache-2.0): TLS, with the aws-lc-rs provider.
- `rustls-platform-verifier` 0.7 (MIT or Apache-2.0): certificate checks by the system.
- `url` 2 (MIT or Apache-2.0): address parsing and redirects.
- `percent-encoding` 2 (MIT or Apache-2.0): credentials inside an address.
- `inventory` 0.3 (MIT or Apache-2.0): registration of model protocols.
- `regex` 1 (MIT or Apache-2.0): `grep` expressions.
- `memchr` 2 (Unlicense or MIT): byte search in files.

## Tests only

- `tempfile` 3 (MIT or Apache-2.0): temporary folders.
- `aws-lc-rs` 1 (ISC and Apache-2.0): used by the `conformance` runner.

## Patched copy

`vendor/fancy-regex` is `fancy-regex` 0.16.2 (MIT), the regex engine under `syntect`,
substituted by the `[patch.crates-io]` table of `app/Cargo.toml`.

- Change: `compile_inner` in `src/compile.rs` returns an `Arc` of the engine and shares it
  between live patterns through a map of `Weak` handles. The field types in `src/lib.rs`
  and `src/vm.rs` follow, and one test is added.
- Reason: `syntect` compiles one engine for each place a pattern appears, which takes about
  100 MB for TypeScript without sharing.
- To update: copy the new registry source here, apply the same change, run the tests in a
  copy of the folder that has an empty `[workspace]` table, and compare the output of
  `text-highlight` over sample files before and after.
