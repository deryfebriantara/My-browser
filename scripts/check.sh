#!/usr/bin/env bash
# Pre-commit and pre-release checks.
#   scripts/check.sh          format, clippy with -D warnings, all tests
#                             (including the WebKit smoke test), dependency audit
#   scripts/check.sh --quick  format and clippy only (used by the git hook)
set -euo pipefail
cd "$(dirname "$0")/.."

quick=0
[[ "${1:-}" == "--quick" ]] && quick=1

echo "== rustfmt"
cargo fmt --all -- --check

echo "== clippy"
cargo clippy --workspace --all-targets --locked -- -D warnings

if (( quick )); then
    exit 0
fi

echo "== test"
cargo test --workspace --locked

echo "== dependency audit"
if ! command -v cargo-audit >/dev/null 2>&1; then
    echo "cargo-audit is not installed: cargo install cargo-audit --locked" >&2
    exit 1
fi
cargo audit

echo "All checks passed."
