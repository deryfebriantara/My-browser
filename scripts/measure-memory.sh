#!/usr/bin/env bash
# Measure the physical footprint of an app and its WebKit/helper processes.
# Usage: scripts/measure-memory.sh [--detail] <app-name>...
set -euo pipefail
cd "$(dirname "$0")/.."
[ -f "$HOME/.cargo/env" ] && source "$HOME/.cargo/env"
cargo run -q --release -p memtool -- "$@"
