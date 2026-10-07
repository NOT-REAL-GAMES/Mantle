#!/bin/bash
# Shared Xcode build phase. Device, simulator and Mac archives stay separate.
set -euo pipefail
script_directory="$(cd "$(dirname "$0")" && pwd)"
repository_root="$(cd "$script_directory/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="$repository_root/target"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}"
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-0}"
export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"
if ! command -v rustup >/dev/null 2>&1; then
    echo "error: Install rustup in ~/.cargo/bin before building Mantle." >&2
    exit 1
fi
toolchain="$(/usr/bin/awk -F '\"' '/^[[:space:]]*channel[[:space:]]*=/ { print $2; exit }' "$repository_root/rust-toolchain.toml")"
[[ -n "$toolchain" ]] || { echo "error: Missing pinned Rust toolchain." >&2; exit 1; }
case "${PLATFORM_NAME:-macosx}" in
    macosx)
        [[ "$(uname -m)" == arm64 ]] || { echo "error: Mantle macOS currently requires an Apple Silicon host." >&2; exit 1; }
        [[ "${ARCHS:-arm64}" == arm64 ]] || { echo "error: Mantle macOS currently requires arm64." >&2; exit 1; }
        export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
        rust_target=""
        ;;
    iphoneos)
        [[ "${ARCHS:-arm64}" == arm64 ]] || { echo "error: Mantle iOS requires arm64." >&2; exit 1; }
        unset MACOSX_DEPLOYMENT_TARGET
        export IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET:-17.0}"
        rust_target=aarch64-apple-ios
        ;;
    iphonesimulator)
        [[ "${ARCHS:-arm64}" == arm64 ]] || { echo "error: This prototype supports Apple Silicon simulators only." >&2; exit 1; }
        unset MACOSX_DEPLOYMENT_TARGET
        export IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET:-17.0}"
        rust_target=aarch64-apple-ios-sim
        ;;
    *) echo "error: Unsupported Apple platform ${PLATFORM_NAME:-unknown}." >&2; exit 1 ;;
esac
arguments=(build --locked --package mantle-native)
if [[ -n "$rust_target" ]]; then
    if ! rustup target list --installed --toolchain "$toolchain" | /usr/bin/grep -qx "$rust_target"; then
        echo "error: Run rustup target add --toolchain $toolchain $rust_target before building this platform." >&2
        exit 1
    fi
    arguments+=(--target "$rust_target")
fi
case "${CONFIGURATION:-Debug}" in
    Debug) ;;
    Release) arguments+=(--release) ;;
    *) echo "error: Unsupported configuration ${CONFIGURATION}." >&2; exit 1 ;;
esac
cd "$repository_root"
if [[ ! -d "$repository_root/vendor/test262-es5/test/suite" ]]; then
    echo "error: The pinned Test262 corpus is missing. Run node tools/test262/prepare.mjs from the repository before building Mantle." >&2
    exit 1
fi
node_command="$(command -v node || true)"
if [[ -z "$node_command" ]]; then
    for candidate in /opt/homebrew/bin/node /usr/local/bin/node; do
        if [[ -x "$candidate" ]]; then node_command="$candidate"; break; fi
    done
fi
[[ -n "$node_command" ]] || { echo "error: Install Node.js or add it to PATH to package the pinned Test262 corpus." >&2; exit 1; }
"$node_command" tools/test262/package.mjs
python3 tools/prepare-js-parser.py
rustup run "$toolchain" cargo "${arguments[@]}"
# Only this generated fixture directory inside Xcode's app bundle is replaced.
: "${TARGET_BUILD_DIR:?Xcode target output is required}"
: "${UNLOCALIZED_RESOURCES_FOLDER_PATH:?Xcode resource path is required}"
resources="$TARGET_BUILD_DIR/$UNLOCALIZED_RESOURCES_FOLDER_PATH"
mkdir -p "$resources"
rm -rf "$resources/fixtures"
/usr/bin/ditto "$repository_root/fixtures/browser" "$resources/fixtures"
mkdir -p "$resources/test262"
/usr/bin/ditto "$repository_root/artifacts/test262-es5/browser-pack/test262.jsonl" "$resources/test262/test262.jsonl"
/usr/bin/ditto "$repository_root/artifacts/test262-es5/browser-pack/LICENSE.test262" "$resources/test262/LICENSE.test262"
