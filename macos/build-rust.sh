#!/bin/bash
# Compatibility entry point; both Apple targets use the shared build phase.
set -euo pipefail
script_directory="$(cd "$(dirname "$0")" && pwd)"
exec /bin/bash "$script_directory/../apple/build-rust.sh"
