#!/usr/bin/env bash
set -euo pipefail

case "${1:-}" in
    x11) export GPUI_SMOKE_COMPOSITOR=X11 ;;
    wayland) export GPUI_SMOKE_COMPOSITOR=Wayland ;;
    *) echo "Usage: $0 x11|wayland" >&2; exit 2 ;;
esac

cargo build --locked -p gpui_platform --no-default-features --features "$1" --example platform_smoke
smoke="${CARGO_TARGET_DIR:-target}/debug/examples/platform_smoke"

unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET
export LIBGL_ALWAYS_SOFTWARE=1
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR="$(mktemp -d)"
compositor_pid=''
cleanup() {
    local status=$?
    if [[ -n "$compositor_pid" ]]; then
        if (( status != 0 )); then
            cat "$XDG_RUNTIME_DIR/sway.log" >&2
        fi
        kill "$compositor_pid" 2>/dev/null || true
        wait "$compositor_pid" 2>/dev/null || true
    fi
    rm -rf "$XDG_RUNTIME_DIR"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

if [[ "$1" == x11 ]]; then
    xvfb-run -a -s '-screen 0 1024x768x24' timeout --kill-after=5s 45s "$smoke"
    exit
fi

# GPUI needs a wl_seat even without input; Sway provides one under its headless backend.
printf 'xwayland disable\noutput HEADLESS-1 resolution 1024x768\n' > "$XDG_RUNTIME_DIR/sway.conf"
WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_RENDERER=pixman \
    sway -c "$XDG_RUNTIME_DIR/sway.conf" > "$XDG_RUNTIME_DIR/sway.log" 2>&1 &
compositor_pid=$!
for attempt in {1..100}; do
    for socket in "$XDG_RUNTIME_DIR"/wayland-*; do
        if [[ -S "$socket" ]]; then
            export WAYLAND_DISPLAY="${socket##*/}"
            timeout --kill-after=5s 45s "$smoke"
            exit
        fi
    done
    kill -0 "$compositor_pid" || break
    sleep 0.1
done
echo 'Sway did not create a Wayland socket.' >&2
exit 1
