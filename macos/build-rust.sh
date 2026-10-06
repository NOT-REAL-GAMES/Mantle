#!/bin/bash
# Xcode build phase: reuse the workspace's Cargo artifacts and stage fixtures.
set -euo pipefail

script_directory="$(cd "$(dirname "$0")" && pwd)"
repository_root="$(cd "$script_directory/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="$repository_root/target"
export MACOSX_DEPLOYMENT_TARGET=14.0

if [[ "$(/usr/bin/uname -m)" != "arm64" ]]; then
    echo "error: Mantle's prototype Xcode target requires an Apple Silicon Mac." >&2
    exit 1
fi
if ! command -v rustup >/dev/null 2>&1; then
    echo "error: rustup was not found. Install Rust in ~/.cargo/bin before building Mantle." >&2
    exit 1
fi
toolchain="$(/usr/bin/awk -F '\"' '/^[[:space:]]*channel[[:space:]]*=/ { print $2; exit }' "$repository_root/rust-toolchain.toml")"
if [[ -z "$toolchain" ]]; then
    echo "error: Could not read the pinned Rust toolchain." >&2
    exit 1
fi

cd "$repository_root"
case "${CONFIGURATION:-Debug}" in
    Debug) rustup run "$toolchain" cargo build --locked --package mantle-native ;;
    Release) rustup run "$toolchain" cargo build --locked --package mantle-native --release ;;
    *) echo "error: Unsupported Xcode build configuration: $CONFIGURATION" >&2; exit 1 ;;
esac

# Only this generated app-bundle directory is replaced. Source fixtures and
# artifacts used by the command-line build are not modified.
resources="$TARGET_BUILD_DIR/$UNLOCALIZED_RESOURCES_FOLDER_PATH"
test -n "$TARGET_BUILD_DIR"
test -n "$UNLOCALIZED_RESOURCES_FOLDER_PATH"
mkdir -p "$resources"
rm -rf "$resources/fixtures"
/usr/bin/ditto "$repository_root/fixtures/browser" "$resources/fixtures"
