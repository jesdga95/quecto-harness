# Working on GPUI

These are traps that past changes fell into. For how GPUI works, read the code
and `docs/`. For what we merge, read [CONTRIBUTING.md](CONTRIBUTING.md).

## Public API and backends

- Implement a platform capability on every backend, or say in the PR which
  backends are left out and why. Say which platforms you did not test.
- When a bug lives in a dependency (wgpu, Swash, cosmic-text, ...), fix or
  report it upstream rather than working around it in GPUI. If GPUI needs a
  workaround until the upstream fix ships, link the upstream issue next to it.
- When renaming or removing public API, keep a `#[deprecated]` alias for a
  release so applications can migrate. Put platform-specific helpers in the
  platform crate, not in `gpui`.
- Add an entry under **Unreleased** in `RELEASE_NOTES.md` for changes that
  applications using GPUI could notice: public API, behavior, observable bug
  fixes, platform support. See the top of that file for the format and what
  doesn't need an entry.

## Platform backends

- When changing platform behavior, build or test on the affected target. A
  macOS workspace build can compile an empty Linux or Windows backend without
  checking the code you changed. Check `x11` and `wayland` independently when
  touching Linux feature gates.
- Never update `App` or a window synchronously from an OS callback. Win32 and
  AppKit re-enter window procedures and delegates while GPUI is already
  updating, which panics with a double borrow or deadlocks. Defer the work to
  the foreground executor.
- Don't make blocking OS calls on the foreground thread: XPC and notification
  services, modal dialogs, the credential store, and system font refreshes.
- Backends differ in which callbacks fire and when (for example, Wayland does
  not send a resize callback for every configure). Check each backend instead
  of assuming another backend's ordering.

## Unsafe code and FFI

- Don't trust OS nullability annotations. AppKit and Win32 APIs documented as
  non-null do return null; check before use.
- Memory passed to the OS by pointer must outlive every use the OS can make of
  it, not only the call.
- Structs shared with shaders must match the shader's layout on Metal, HLSL and
  WGSL, with no implicit padding.
- Write a `SAFETY` comment for each `unsafe` block. Don't mark a function
  `unsafe fn` only because its body contains `unsafe`.

## Rendering and caching

- Anything that changes what a cached view paints, such as inherited opacity,
  must be part of its reuse key and must be available in prepaint, where reuse
  is decided.
- Frame buffers that cached views index by recorded ranges are append-only.
  Removing or reordering entries makes reused ranges point at the wrong data.
- Atlas and texture lookups can miss after eviction or device loss. Handle the
  `None` instead of unwrapping.
- Callbacks and tasks stored on an entity capture `WeakEntity`, not `Entity`,
  so they don't keep it alive.

## Tests and benchmarks

- When fixing a bug, write the regression test first and confirm it fails, then
  make the fix and confirm the test passes. Drive the real event sequence rather
  than calling the fixed function directly.
- In GPUI tests that drive `run_until_parked()`, use
  `cx.background_executor().timer(duration)` rather than `smol::Timer::after`.
  The test dispatcher needs to see the timer to advance the task.
- Use `cx.is_test()` for behavior that must differ under tests, not
  `cfg(feature = "test-support")`: applications may compile `test-support` into
  production builds. Gate test-only helpers with
  `cfg(any(test, feature = "test-support"))`.
- Never assert wall-clock durations in tests. Use the test scheduler's clock.
- Keep performance benchmarks on `bench-support`, not `test-support`. The
  deterministic test scheduler is not representative of the platform executor.
- The browser gallery in `crates/gpui_platform_web/examples/hello_web` has its own Cargo
  workspace and toolchain. Test it from that directory; root workspace tests
  do not build or run the gallery.
