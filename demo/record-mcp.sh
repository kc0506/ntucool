#!/usr/bin/env bash
# ntucool MCP demo recorder.
#
#   ./demo/record-mcp.sh
#
# Records an interactive Claude Code session in this repo with asciinema,
# masks personal data with demo/redact_cast.py, and renders a GIF via agg.
# You drive Claude Code; this script handles everything around it.
set -e

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

for bin in asciinema agg python3 claude; do
  command -v "$bin" >/dev/null || { echo "missing dependency: $bin" >&2; exit 1; }
done

raw="demo/mcp.raw.cast"
cast="demo/mcp.cast"
gif="demo/mcp.gif"

cat <<'TIPS'
─────────────────────────────────────────────────────────────────────────
  ntucool MCP demo recording
─────────────────────────────────────────────────────────────────────────
  Suggested prompts inside Claude Code (one at a time):

    1.  列出我這學期修了哪些課
    2.  「型別與程式語言」這門課有什麼最新公告？
    3.  我最近有哪些作業要交？

  When done: type  /exit  (or Ctrl+C twice) — recording stops on exit.
  What you see live is real; personal data is masked afterwards.
─────────────────────────────────────────────────────────────────────────
TIPS

read -r -p "Press Enter to start recording…"

# --dangerously-skip-permissions: no permission prompts mid-recording. The
# demo only exercises ntucool read tools; nothing here writes or deletes.
asciinema rec \
  --cols 120 --rows 32 \
  --idle-time-limit 2 \
  --title "ntucool MCP demo" \
  --overwrite \
  --command "claude --dangerously-skip-permissions" \
  "$raw"

echo
echo "→ masking personal data…"
python3 demo/redact_cast.py "$raw" "$cast"

echo "→ verifying the redacted cast…"
if asciinema cat "$cast" 2>/dev/null | grep -aE "洪愷希|HONG, CASEY|b10401006" >/dev/null; then
  echo "  ⚠ residual PII found in $cast — inspect and edit manually before sharing"
else
  echo "  ok"
fi

echo "→ rendering GIF…"
# agg's default font chain has no CJK — 哪/內/etc. would drop. Pin a Latin
# mono first, then WenQuanYi Zen Hei Mono as the CJK fallback. Bumping
# --font-size from the default 16 makes text crisp at README scale.
agg \
  --speed 2 \
  --idle-time-limit 1 \
  --font-size 22 \
  --text-font-family "DejaVu Sans Mono,Noto Sans Mono CJK TC" \
  "$cast" "$gif"

echo
echo "Done."
printf "  %-6s  %s\n" raw  "$raw  (review then delete — still has real data)"
printf "  %-6s  %s\n" cast "$cast"
printf "  %-6s  %s\n" gif  "$gif"
echo
echo "Replay:  asciinema play $cast"
echo "Upload:  asciinema upload $cast"
