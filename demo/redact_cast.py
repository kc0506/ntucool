#!/usr/bin/env python3
"""Mask personal data in an asciinema .cast file.

The .cast format is JSON-Lines: a header object on line 1, then one
`[timestamp, kind, data]` event per line. We pass output events (`kind ==
"o"`) through the same `redact()` used for the CLI demo so the masking rules
stay in one place.

Caveat: asciinema events are byte-stream chunks. If a sensitive value happens
to be split across two consecutive events (rare, but possible during live
streaming), the per-event replacement misses it. `record-mcp.sh` runs a
verification grep on the redacted output and warns when that happens — fix
those by hand if it ever fires.
"""

import json
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from redact import redact


def main() -> None:
    if len(sys.argv) != 3:
        sys.exit("usage: redact_cast.py <input.cast> <output.cast>")
    src, dst = sys.argv[1], sys.argv[2]

    with open(src) as fi, open(dst, "w") as fo:
        fo.write(fi.readline())  # header (a JSON object on line 1)
        for line in fi:
            event = json.loads(line)
            if len(event) >= 3 and event[1] == "o":
                event[2] = redact(event[2])
            fo.write(json.dumps(event, ensure_ascii=False) + "\n")


if __name__ == "__main__":
    main()
