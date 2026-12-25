#!/usr/bin/env bash
# Decide which CI jobs a change needs.
#
# Reads NUL-separated changed paths on stdin and prints `job=true|false` lines
# for run_tests.yml. Pass `--all` to request every job without reading paths.
#
# A path that no rule recognizes requests every job, so new files and
# directories are checked in full until they are classified here.
set -euo pipefail

native_linux=false     # tests, Clippy, doctests, examples and API docs on Linux
native_macos=false     # tests and Clippy on macOS
native_windows=false   # tests and Clippy on Windows
miri=false      # Miri on the scheduler
deps=false      # cargo-shear, license checks and dependency review
scripts=false   # script and workflow linters (ShellCheck, actionlint, zizmor)
linux=false     # platform smokes, one per backend
windows=false
metal=false
web=false
ios=false

all() {
    miri=true deps=true scripts=true
    natives
    platforms
}

natives() {
    native_linux=true native_macos=true native_windows=true
}

platforms() {
    linux=true windows=true metal=true web=true ios=true
}

classify() {
    local path="$1"

    case "$path" in
        website/*) ;;
        Cargo.toml | Cargo.lock | */Cargo.toml | */Cargo.lock) deps=true ;;
        LICENSE-* | */LICENSE-* | script/licenses/* | script/check-licenses) deps=true ;;
    esac

    case "$path" in
        .github/* | script/* | *.sh) scripts=true ;;
    esac

    case "$path" in
        # The site and docs have their own workflows.
        docs/* | website/*) ;;
        .github/workflows/check_docs.yml | .github/workflows/deploy_docs.yml) ;;

        crates/gpui_scheduler/*) miri=true; natives; platforms ;;

        # Manifests and build scripts are resolved and compiled on every
        # host, even for a crate whose source is gated to one platform.
        crates/*/Cargo.toml | crates/*/build.rs) natives; platforms ;;

        # These backends are gated at the crate root, so their source only
        # reaches the hosts and smokes that compile it.
        crates/gpui_platform_linux/*) native_linux=true linux=true ;;
        crates/gpui_platform_windows/* | crates/gpui_renderer_d3d11/*) native_windows=true windows=true ;;
        crates/gpui_platform_macos/*) native_macos=true metal=true ;;
        crates/gpui_platform_apple/*) native_macos=true metal=true ios=true ;;
        crates/gpui_platform_ios/*) ios=true ;;

        # These backends also compile on the native hosts.
        crates/gpui_renderer_wgpu/*) natives; linux=true web=true ;;
        crates/gpui_platform_web/*) natives; web=true ;;

        # Every other crate is shared by all platforms.
        crates/*) natives; platforms ;;

        # Agent instructions and skills are not built or tested.
        .agents/*) ;;

        # Markdown outside the crates is prose. Markdown inside a crate can be
        # included in rustdoc, so it is matched as crate source above.
        *.md) ;;

        *) all ;;
    esac
}

if [[ "${1:-}" == --all ]]; then
    all
else
    while IFS= read -r -d '' path; do
        classify "$path"
    done
fi

native=false
if [[ "$native_linux$native_macos$native_windows" == *true* ]]; then
    native=true
fi

platform=false
if [[ "$linux$windows$metal$web$ios" == *true* ]]; then
    platform=true
fi

for job in native native_linux native_macos native_windows miri deps scripts platform linux windows metal web ios; do
    echo "$job=${!job}"
done
