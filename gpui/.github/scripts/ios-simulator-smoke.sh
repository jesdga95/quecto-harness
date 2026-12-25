#!/usr/bin/env bash
set -euo pipefail

workspace="$(pwd -P)"
diagnostics="$workspace/target/ci-ios"
mkdir -p "$diagnostics"
exec > >(tee "$diagnostics/smoke.log") 2>&1
test "$(uname -m)" = arm64
target=aarch64-apple-ios-sim
target_dir="${CARGO_TARGET_DIR:-"$workspace/target"}"
if [[ "$target_dir" != /* ]]; then
    target_dir="$workspace/$target_dir"
fi

scratch="$(mktemp -d "${TMPDIR:-/tmp}/gpui-ios-smoke.XXXXXXXX")"
device=''
app_executable=''
cleanup() {
    local status=$?
    trap - EXIT
    if [[ -n "$device" ]]; then
        if (( status != 0 )) && [[ -n "$app_executable" ]]; then
            xcrun simctl spawn "$device" log show --last 2m --style compact \
                --predicate "process == \"$app_executable\"" || true
        fi
        xcrun simctl shutdown "$device" || true
        xcrun simctl delete "$device" || status=1
    fi
    rm -rf "$scratch"
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

xcodebuild -version
sdk_version="$(xcrun --sdk iphonesimulator --show-sdk-version)"
xcrun simctl list -j runtimes > "$scratch/runtimes.json"
python3 - "$scratch/runtimes.json" "$sdk_version" > "$scratch/selection" <<'PY'
import json
import sys

def version(value):
    return tuple(map(int, value.split(".")))

with open(sys.argv[1]) as source:
    runtimes = [
        runtime for runtime in json.load(source)["runtimes"]
        if runtime["isAvailable"] and runtime["identifier"].startswith("com.apple.CoreSimulator.SimRuntime.iOS-")
    ]
# Allow an installed patch release of the SDK's simulator runtime.
matches = [runtime for runtime in runtimes if version(runtime["version"])[:2] == version(sys.argv[2])[:2]]
if not matches:
    available = ", ".join(sorted({runtime["version"] for runtime in runtimes}, key=version)) or "none"
    sys.exit(f"No installed iOS runtime matches SDK {sys.argv[2]} (available: {available}).")
runtime = max(matches, key=lambda runtime: version(runtime["version"]))
device_type = next((device for device in runtime.get("supportedDeviceTypes", [])
                    if device["productFamily"] == "iPhone"), None)
if device_type is None:
    sys.exit(f"iOS runtime {runtime['version']} does not advertise an iPhone device type.")
print(runtime["identifier"], device_type["identifier"])
PY
read -r runtime device_type < "$scratch/selection"

bash crates/gpui_platform_ios/examples/ios/build-simulator.sh --locked
app="$target_dir/gpui-ios-example/GPUIIosExample.app"
bundle_id="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Info.plist")"
app_executable="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Info.plist")"
export IPHONEOS_DEPLOYMENT_TARGET
IPHONEOS_DEPLOYMENT_TARGET="$(/usr/libexec/PlistBuddy -c 'Print :MinimumOSVersion' "$app/Info.plist")"
cargo test --locked -p gpui_platform_ios --test text_input --target "$target" --no-run \
    --message-format=json-render-diagnostics > "$scratch/cargo.json"
harness="$(python3 - "$scratch/cargo.json" <<'PY'
import json
import os
import sys

with open(sys.argv[1]) as source:
    executables = [
        event["executable"] for event in map(json.loads, source)
        if event.get("reason") == "compiler-artifact" and event.get("executable")
        and event["target"]["name"] == "text_input" and event["target"]["kind"] == ["test"]
    ]
if len(executables) != 1 or not os.path.isfile(executables[0]):
    sys.exit("Expected one text_input test executable in Cargo's build output")
print(os.path.abspath(executables[0]))
PY
)"

device="$(xcrun simctl create "${scratch##*/}" "$device_type" "$runtime")"
xcrun simctl boot "$device"
xcrun simctl bootstatus "$device" -b
xcrun simctl install "$device" "$app"
launch_result="$(xcrun simctl launch "$device" "$bundle_id")"
echo "$launch_result"
pid="${launch_result#"$bundle_id: "}"
if [[ ! "$pid" =~ ^[1-9][0-9]*$ ]]; then
    echo 'simctl launch did not return the example process ID' >&2
    exit 1
fi

# Check the example did not crash immediately after simctl launch returned.
sleep 5
ps -ww -p "$pid" -o stat= -o comm= | awk -v executable="$app_executable" '
    $1 !~ /^Z/ && ($2 == executable || $0 ~ ("/" executable "$")) { alive = 1 }
    END { exit !alive }
'
xcrun simctl io "$device" screenshot "$diagnostics/example.png" || echo 'Could not capture screenshot' >&2

xcrun simctl spawn "$device" "$harness" | tee "$diagnostics/text-input.log"
grep -Fxq 'UIKit text input native protocol smoke test passed' "$diagnostics/text-input.log"
