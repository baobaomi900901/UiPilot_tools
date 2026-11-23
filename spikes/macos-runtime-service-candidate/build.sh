#!/bin/bash
# Build only. Run the C ABI check in a separate executable, never launch the service.
set -euo pipefail
umask 077
export PYTHONDONTWRITEBYTECODE=1 MACOSX_DEPLOYMENT_TARGET=15.7.4
here=$(cd "$(dirname "$0")" && pwd)
base="$here/../macos-xpc-boundary-probe"
out=$(mktemp -d /private/tmp/uipilot-fixed-engine.XXXXXX)
echo "Candidate output: $out"
target_dir="${CARGO_TARGET_DIR:-$out/target}"
cargo build --offline --locked --manifest-path "$here/Cargo.toml" --target aarch64-apple-darwin --target-dir "$target_dir"
library="$target_dir/aarch64-apple-darwin/debug/libuipilot_fixed_engine_candidate.a"
sdk=$(xcrun --sdk macosx --show-sdk-path)
flags=(-isysroot "$sdk" -arch arm64 -mmacosx-version-min=15.7.4 -Wall -Wextra -Werror)
xcrun clang "${flags[@]}" "$here/local_test.c" "$library" -framework Security -framework CoreFoundation -o "$out/local-engine-check"
"$out/local-engine-check"
app="$out/FixedEngineCandidate.app"
service="$app/Contents/XPCServices/BoundaryService.xpc"
mkdir -p "$app/Contents/MacOS" "$service/Contents/MacOS"
cp "$base/Host-Info.plist" "$app/Contents/Info.plist"
cp "$base/Service-Info.plist" "$service/Contents/Info.plist"
plutil -replace CFBundleIdentifier -string org.uipilot.probe.fixed-engine "$app/Contents/Info.plist"
plutil -replace CFBundleIdentifier -string org.uipilot.probe.fixed-engine.service "$service/Contents/Info.plist"
flags+=(-fobjc-arc -fblocks -DUIPILOT_FIXED_ENGINE_CANDIDATE)
common=("$base/native/protocol.m" "$base/native/adapter.m" "$base/native/preflight.m" "$base/native/policy.c")
xcrun clang "${flags[@]}" "${common[@]}" "$base/native/host.m" -framework Foundation -framework Security -o "$app/Contents/MacOS/XpcBoundaryProbe"
xcrun clang "${flags[@]}" -DUIPILOT_FIXED_ENGINE_SERVICE "${common[@]}" "$base/native/service.m" "$library" -framework Foundation -framework Security -o "$service/Contents/MacOS/BoundaryService"
# A fixture must actually be linked into the service, and never into the host.
python3 - "$app/Contents/MacOS/XpcBoundaryProbe" "$service/Contents/MacOS/BoundaryService" <<'PYCODE'
import subprocess, sys
for binary, expected in zip(sys.argv[1:], [False, True]):
    symbols = subprocess.check_output(["/usr/bin/nm", "-gU", binary], text=True)
    assert any(line.endswith(" T _uipilot_check_fixed_package") for line in symbols.splitlines()) == expected
PYCODE
identity=${UIPILOT_XPC_SIGN_IDENTITY:--}
codesign --force --sign "$identity" --entitlements "$base/Service.entitlements" "$service"
codesign --force --sign "$identity" "$app"
python3 "$base/validator.py" "$app" --fixed-engine-candidate | tee "$out/validation.json"
status=0
"$app/Contents/MacOS/XpcBoundaryProbe" --preflight > "$out/preflight.json" || status=$?
python3 - "$out/preflight.json" "$status" "$identity" <<'PY'
import json, sys
with open(sys.argv[1]) as stream:
    report = json.load(stream)
assert report['connectionsCreated'] == 0
accepted = {('blockedSigningIdentity', 3)}
if sys.argv[3] != '-':
    accepted.add(('eligibleNotConnected', 0))
assert (report['status'], int(sys.argv[2])) in accepted
PY
