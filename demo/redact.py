#!/usr/bin/env python3
"""Mask personal data in `cool` output before it lands in the demo GIF.

Reads stdin, writes masked stdout. The commands stay real; sensitive values
are blanked with █ bars so it is unambiguous they are redacted — not swapped
for plausible-looking fakes:

  - identity     : real name / student id
  - `cool grade` : current / final grades
  - submissions  : earned scores (the assignment total is kept — it is not
                   personal, and keeps the demo readable)

Used by demo/bin/cool, which pipes the real `cool` through this filter.
"""

import re
import sys
import unicodedata

MASK = "█"


def _width(s: str) -> int:
    """Terminal display width — CJK characters occupy 2 cells."""
    return sum(2 if unicodedata.east_asian_width(c) in ("W", "F") else 1 for c in s)


def _mask(s: str) -> str:
    """Replace a value with a █ bar of the same display width."""
    return MASK * _width(s)


# Real identity values -> masked, keeping the leading character of the name
# and the b104010 prefix of the student id.
IDENTITY = {
    "洪愷希": "洪" + _mask("愷希"),
    "HONG, CASEY": "H" + _mask("ONG, CASEY"),
    "b10401006": "b104010" + _mask("06"),
}


def redact(text: str) -> str:
    for real, masked in IDENTITY.items():
        text = text.replace(real, masked)

    # `cool grade`: mask each "<value> (<letter>)" grade; keep "— (—)" (no grade).
    def mask_grade(mo: re.Match) -> str:
        label, value, letter = mo.group(1), mo.group(2), mo.group(3)
        if value == "—":
            return mo.group(0)
        return f"{label}{_mask(value)} ({_mask(letter)})"

    text = re.sub(r"(current: |final: )(\S+) \(([^)]*)\)", mask_grade, text)

    # `cool submission mine`: mask the earned score, keep the assignment total.
    def mask_score(mo: re.Match) -> str:
        earned, total = mo.group(1), mo.group(2)
        if earned == "—":
            return mo.group(0)
        return f"— {_mask(earned)}/{total} (graded)"

    return re.sub(r"— ([^/\s]+)/(\d+) \(graded\)", mask_score, text)


if __name__ == "__main__":
    sys.stdout.write(redact(sys.stdin.read()))
