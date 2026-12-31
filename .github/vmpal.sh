#!/usr/bin/env bash
# The macOS gate of workflows/ci.yml, for a disposable macOS VM.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

export TZ=UTC CARGO_TERM_COLOR=always RUSTUP_TOOLCHAIN=1.101.0

just check
