#!/bin/bash
# Exercise both signing profiles using copies of a prebuilt acceptance host.
set -euo pipefail
[[ $# == 1 && -d "$1/Contents" ]]
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
root=$(cd "$(dirname "$0")" && pwd -P)
unset UIPILOT_XPC_SIGN_IDENTITY
for profile in plain hardened; do
    input="$stage/$profile.app"
    result="$stage/$profile-result.app"
    ditto "$1" "$input"
    args=(--options 0)
    if [[ "$profile" == hardened ]]; then
        args=(--options runtime --runtime-version 15.2.0)
    fi
    codesign --force --sign - --preserve-metadata=entitlements "${args[@]}" "$input"
    bash "$root/stage-macos-plugin-runtime.sh" "$input" "$result"
    for component in "$result" "$result/Contents/XPCServices/PluginRuntime.xpc"; do
        codesign --display -vvv "$component" 2> "$stage/signature"
        if [[ "$profile" == hardened ]]; then
            grep -Eq '^CodeDirectory .*flags=0x10002\(adhoc,runtime\)' "$stage/signature"
            grep -Fxq 'Runtime Version=15.2.0' "$stage/signature"
        else
            grep -Eq '^CodeDirectory .*flags=0x2\(adhoc\)' "$stage/signature"
            if grep -q '^Runtime Version=' "$stage/signature"; then exit 1; fi
        fi
    done
done
