# Demo recordings

Terminal demos for ntucool.

## CLI demo

![cool CLI demo](cli.gif)

The `cool` CLI, recorded with [VHS](https://github.com/charmbracelet/vhs) —
scripted in `cli.tape`, deterministic and re-runnable.

```sh
./demo/record.sh
```

Needs `vhs`, `ttyd` and `ffmpeg` on `PATH`. The script puts `demo/bin` first on
`PATH` so `cool` in the tape resolves to a masking wrapper, then runs VHS.

## MCP demo

A real interactive Claude Code session that drives the `ntucool-mcp` server,
recorded with [asciinema](https://asciinema.org). You drive Claude Code; the
script handles setup, masking, and GIF rendering.

```sh
./demo/record-mcp.sh
```

Needs `asciinema`, `agg`, `python3` and `claude` on `PATH`. The script prints
three suggested prompts, starts the recording, and after you `/exit` Claude
Code it masks personal data and writes `demo/mcp.cast` + `demo/mcp.gif`.

VHS is scripted, asciinema is live: VHS for the CLI gives a deterministic
artifact, asciinema for the agent session captures real timing and reasoning
that scripting would flatten.

## Files

| File | Purpose |
|---|---|
| `cli.tape`        | VHS script for the CLI demo |
| `record.sh`       | CLI demo entry point |
| `bin/cool`        | Masking wrapper: runs the real `cool`, filters its output |
| `redact.py`       | Masks personal data (name, student id, grades) with █ bars |
| `redact_cast.py`  | Applies the same masking to an asciinema `.cast` file |
| `record-mcp.sh`   | MCP demo entry point (asciinema + Claude Code + agg) |
| `cli.gif`         | CLI demo output |
| `mcp.cast` / `mcp.gif` | MCP demo output |

## Why the wrapper / why mask?

`cool` and the MCP server talk to a real NTU COOL account, so output carries
personal data — name, student id, grades. Both demos mask those values with
`█` bars: the commands and the agent's behaviour on screen are real, and the
redacted spots read unambiguously as redacted rather than as plausible fakes.
Grades and submission scores are matched by shape (`current:`/`final:`,
`— N/M (graded)`), so a new course is masked too.

To re-target either demo at a different account, edit the `IDENTITY` map in
`redact.py`.
