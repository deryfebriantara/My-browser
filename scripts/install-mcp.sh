#!/usr/bin/env bash
# Register the Nesaia MCP server with Claude Code (user scope, available from
# any directory).
# Usage: scripts/install-mcp.sh [claude-profile-dir]   (default: ~/.claude)
set -euo pipefail
cd "$(dirname "$0")/.."

BIN="$PWD/dist/Nesaia.app/Contents/MacOS/nesaia"
[ -x "$BIN" ] || scripts/bundle.sh
export CLAUDE_CONFIG_DIR="${1:-${CLAUDE_CONFIG_DIR:-$HOME/.claude}}"
CLAUDE="$(command -v claude)" || { echo "claude command not found in PATH" >&2; exit 1; }

"$CLAUDE" mcp remove -s user my-browser >/dev/null 2>&1 || true
"$CLAUDE" mcp remove -s user nesaia >/dev/null 2>&1 || true
"$CLAUDE" mcp add -s user nesaia -- "$BIN" --mcp
echo "Registered in profile $CLAUDE_CONFIG_DIR. Start a new Claude Code session for Nesaia tools to appear."
