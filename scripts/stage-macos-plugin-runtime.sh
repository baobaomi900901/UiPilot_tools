#!/bin/bash
# Make a new internal test bundle from the current checkout's built host.
# Sign only the new copy; preserve the input app's exact host entitlement profile.
set -euo pipefail
umask 077
if [[ $# != 2 || ! -d "$1/Contents" || -e "$2" || "$2" != *.app ]]; then
    echo 'Usage: stage-macos-plugin-runtime.sh BUILT_UIPILOT.app NEW_INTERNAL.app' >&2
    exit 2
fi
root=$(cd "$(dirname "$0")/.." && pwd -P)
source_app=$(cd "$1" && pwd -P)
destination=$(cd "$(dirname "$2")" && pwd -P)/$(basename "$2")
stage=$(mktemp -d "$(dirname "$destination")/.uipilot-runtime.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
app="$stage/UiPilot.app"
dir="$root/src-tauri/macos-plugin-runtime"
test "$(plutil -extract CFBundleIdentifier raw "$source_app/Contents/Info.plist")" = com.uipilot.launcher
exe=$(plutil -extract CFBundleExecutable raw "$source_app/Contents/Info.plist")
test "$exe" = UiPilot_tools
/usr/bin/nm -gU "$source_app/Contents/MacOS/$exe" > "$stage/host-symbols"
grep -q ' _uipilot_runtime_host_preflight$' "$stage/host-symbols"
codesign --verify --deep --strict "$source_app"
codesign --display --entitlements - --xml "$source_app" > "$stage/host-entitlements.plist"
python3 - "$stage/host-entitlements.plist" <<'PYCODE'
import pathlib, plistlib, sys
raw = pathlib.Path(sys.argv[1]).read_bytes()
d = plistlib.loads(raw) if raw else {}
if not isinstance(d,dict) or (d and not (list(d)==["com.apple.security.files.bookmarks.app-scope"] and next(iter(d.values())) is True)):
    raise SystemExit("unsupported input host entitlement profile")
PYCODE
export MACOSX_DEPLOYMENT_TARGET=15.7.4
target_dir=$(cargo metadata --offline --locked --manifest-path "$dir/engine/Cargo.toml" --format-version=1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
cargo build --offline --locked --release --manifest-path "$dir/engine/Cargo.toml" --target aarch64-apple-darwin
ditto "$source_app" "$app"
service="$app/Contents/XPCServices/PluginRuntime.xpc"
test ! -e "$service"
mkdir -p "$service/Contents/MacOS"
cp "$dir/Service-Info.plist" "$service/Contents/Info.plist"
smoke_flags=()
case "${UIPILOT_XPC_SANDBOX_SMOKE:-0}" in
    0) ;;
    1) smoke_flags=(-DUIPILOT_SANDBOX_SMOKE "$dir/sandbox_smoke.c") ;;
    *) echo 'invalid sandbox smoke build option' >&2; exit 2 ;;
esac
xcrun clang ${smoke_flags[@]+"${smoke_flags[@]}"} -arch arm64 -mmacosx-version-min=15.7.4 -fobjc-arc -fblocks -Wall -Wextra -Werror \
    "$dir/identity.m" "$dir/service.m" "$target_dir/aarch64-apple-darwin/release/libuipilot_macos_plugin_service.a" \
    -framework Foundation -framework Security -o "$service/Contents/MacOS/PluginRuntime"
identity=${UIPILOT_XPC_SIGN_IDENTITY:--}
codesign -dvvv "$source_app" 2> "$stage/input-signature"
runtime_version=$(sed -n 's/^Runtime Version=//p' "$stage/input-signature")
service_options=()
if grep -Eq '^CodeDirectory .*flags=.*[(,]runtime[,)]' "$stage/input-signature"; then
    [[ "$runtime_version" =~ ^[0-9]+(\.[0-9]+){0,2}$ ]]
    service_options=(--options runtime --runtime-version "$runtime_version")
elif [[ "$identity" != - ]]; then
    # Distribution services always opt into Hardened Runtime.
    service_options=(--options runtime)
fi
codesign --force --sign "$identity" ${service_options[@]+"${service_options[@]}"} --entitlements "$dir/Service.entitlements" "$service"
if [[ -s "$stage/host-entitlements.plist" ]]; then
    codesign --force --preserve-metadata=flags,runtime --sign "$identity" --entitlements "$stage/host-entitlements.plist" "$app"
else
    codesign --force --preserve-metadata=flags,runtime --sign "$identity" "$app"
fi
codesign --verify --strict --deep "$app"
# Check the running host against the service after signing. codesign verification
# alone does not exercise the product identifier, entitlements or same-team policy.
expected_code=0
expected_report='{"status":"eligibleNotConnected","connectionsCreated":0}'
if [[ "$identity" = - ]]; then
    expected_code=3
    expected_report='{"status":"blockedSigningIdentity","connectionsCreated":0}'
fi
code=0
"$app/Contents/MacOS/$exe" --plugin-runtime-preflight > "$stage/report" || code=$?
if [[ "$code" != "$expected_code" || "$(cat "$stage/report")" != "$expected_report" ]]; then
    echo 'Staged host rejected the expected Runtime signing profile' >&2
    exit 1
fi
cat "$stage/report"
# Darwin renamex_np with RENAME_EXCL makes publication atomic even if another
# process creates the destination between our initial check and this step.
python3 - "$app" "$destination" <<'PYCODE'
import ctypes, os, sys
libc = ctypes.CDLL(None, use_errno=True)
rename = libc.renamex_np
rename.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint]
if rename(os.fsencode(sys.argv[1]), os.fsencode(sys.argv[2]), 0x00000004):
    err = ctypes.get_errno()
    raise OSError(err, os.strerror(err), sys.argv[2])
PYCODE
