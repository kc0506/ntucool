#!/usr/bin/env bash
# Regenerate the ntucool CLI demo GIF -> demo/cli.gif
#
#   ./demo/record.sh
#
# Requires vhs, ttyd and ffmpeg on PATH. Records the real `cool` CLI with
# personal data redacted (see demo/bin/cool + demo/redact.py).
set -e

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

for bin in vhs ttyd ffmpeg; do
  command -v "$bin" >/dev/null || { echo "missing dependency: $bin" >&2; exit 1; }
done

export DEMO_BIN="$root/demo/bin"
chmod +x demo/bin/cool

exec vhs demo/cli.tape
