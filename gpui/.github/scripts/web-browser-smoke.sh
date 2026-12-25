#!/usr/bin/env bash
set -euo pipefail

workspace="$(pwd -P)"
diagnostics="$workspace/target/ci-web"
mkdir -p "$diagnostics"
cd "$workspace/crates/gpui_platform_web/examples/hello_web"
: "${CHROME_BINARY:?Set CHROME_BINARY to the Chromium executable path}"
export CHROME_BINARY
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_DEV_INCREMENTAL=false

# The HTTP test needs the nonblocking event-listener backend on the browser main thread.
cargo tree --locked --target wasm32-unknown-unknown -e features,no-dev > "$diagnostics/wasm-features.txt"
if grep -F 'event-listener feature "std"' "$diagnostics/wasm-features.txt"; then
    echo 'event-listener/std must not be enabled in the Wasm gallery' >&2
    exit 1
fi

# Build all gallery bins with its atomic/shared-memory configuration. Trunk
# reuses these artifacts, and only runs wasm-bindgen for the four bins
# exercised by the browser tests.
cargo build --locked --target wasm32-unknown-unknown --bins

scratch="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/gpui-web-smoke.XXXXXXXX")"
index="$(mktemp "$PWD/.smoke-index.XXXXXXXX")"
trunk_pid=''
cleanup() {
    local status=$?
    if [[ -n "$trunk_pid" ]]; then
        kill "$trunk_pid" 2>/dev/null || true
        wait "$trunk_pid" 2>/dev/null || true
    fi
    rm -rf "$scratch"
    rm -f "$index"
    return "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# Keep the actual gallery routes and JS. Trunk needs one main pipeline to
# suppress its implicit all-bins build; Trunk.toml disables auto-start scripts.
awk '
    /data-trunk.*data-bin=/ && !/data-bin="(input|font-fallback-test|queue-test|http-client-test)"/ { next }
    /data-bin="input"/ { sub(/ data-type="worker"/, "") }
    { print }
' index.html > "$index"

# Qualify the software WebGL2 fallback without disabling Chromium's sandbox.
cat > "$scratch/chromium" <<'SH'
#!/usr/bin/env bash
exec "$CHROME_BINARY" --use-gl=angle --use-angle=swiftshader \
    --enable-unsafe-swiftshader --disable-dev-shm-usage "$@"
SH
chmod +x "$scratch/chromium"
export CHROME="$scratch/chromium"

origin=http://127.0.0.1:8080
trunk serve --config Trunk.toml "$index" --html-output index.html --locked --dist "$scratch/dist" \
    --open=false --no-autoreload --skip-version-check --watch "$index" \
    > >(tee "$diagnostics/trunk.log") 2>&1 &
trunk_pid=$!
for (( attempt = 0; attempt < 900; attempt++ )); do
    if ! kill -0 "$trunk_pid" 2>/dev/null; then
        echo 'Trunk exited before the gallery was ready' >&2
        exit 1
    fi
    if http_status=$(curl --silent --max-time 2 --dump-header "$diagnostics/headers.txt" --output /dev/null --write-out '%{http_code}' "$origin/"); then
        # Trunk starts listening after its first build attempt even if it failed.
        if [[ "$http_status" != 200 || ! -s "$scratch/dist/index.html" ]]; then
            echo "Trunk started without a usable gallery (HTTP $http_status)" >&2
            exit 1
        fi
        if ! grep -Eiq '^cross-origin-opener-policy: *same-origin[[:space:]]*$' "$diagnostics/headers.txt" ||
           ! grep -Eiq '^cross-origin-embedder-policy: *require-corp[[:space:]]*$' "$diagnostics/headers.txt"; then
            echo 'Trunk served the gallery without its shared-memory isolation headers' >&2
            cat "$diagnostics/headers.txt" >&2
            exit 1
        fi
        break
    fi
    sleep 2
done
if (( attempt == 900 )); then
    echo 'Timed out waiting for the locked Trunk build and server' >&2
    exit 1
fi

for test in test_queue.mjs test_http_client.mjs test_canvas_fallback.mjs; do
    timeout 180s node "$test" "$origin"
done
