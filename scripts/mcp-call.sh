#!/usr/bin/env bash
# One-shot JSON-RPC tool invoker for `cool mcp`.
# Spawns the server, runs the init handshake, calls one tool, prints the result.
#
# Usage:
#   mcp-call.sh <tool> [json_args]
# Examples:
#   mcp-call.sh whoami
#   mcp-call.sh courses_list '{"filter": "active"}'
#   mcp-call.sh courses_resolve '{"query": "Embodied"}'

set -e

TOOL="${1:?usage: mcp-call.sh <tool> [json_args]}"
ARGS="${2:-{\}}"

REPO="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${COOL_BIN:-$REPO/target/release/cool}"

if [ ! -x "$BIN" ]; then
  echo "binary not found: $BIN — run cargo build --release -p ntucool" >&2
  exit 1
fi

# Build the 4-message exchange: init, init-notify, tool call, then EOF.
{
  printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"mcp-call","version":"0"}}}'
  printf '%s\n' '{"jsonrpc":"2.0","method":"notifications/initialized"}'
  printf '%s\n' "$(jq -nc --arg t "$TOOL" --argjson a "$ARGS" \
    '{jsonrpc:"2.0", id:2, method:"tools/call", params:{name:$t, arguments:$a}}')"
  # Hold stdin open long enough for paginated calls (files_search across all
  # courses, modules_get with items, etc.) to finish before we EOF and the
  # server exits. Override with COOL_MCP_TIMEOUT for slower tools.
  sleep "${COOL_MCP_TIMEOUT:-5}"
} | "$BIN" mcp 2>/dev/null \
  | jq -c 'select(.id == 2) | .result.content[0].text | fromjson? // .'
