#!/usr/bin/env python3
"""Tells every error that Harbor logged in a story, and fails when there is one that nobody agreed to.

  crates/harbor-proof/errors.py <file with a story and a line on each line>

Harbor goes on after an error it logs, and a story that only looks at the money would not notice.
"""

import collections
import re
import sys

# A story that breaks something on purpose, what Harbor logs then, and why that is right.
AGREED = ()


def main():
    found = collections.Counter()
    shown = {}
    for line in open(sys.argv[1], errors="replace"):
        story, _, said = line.rstrip("\n").partition("\t")
        said = re.sub(r"\x1b\[[0-9;]*m", "", said)
        if any(story == s and what in said for s, what, _ in AGREED):
            continue
        # The same error with another number or time is the same.
        kind = (story, re.sub(r"[0-9a-f-]{36}|\d+", "#", said))
        found[kind] += 1
        shown.setdefault(kind, said)
    print(f"== {found.total()} errors that Harbor logged and nobody agreed to")
    for kind, times in found.most_common():
        print(f"   {times} in {kind[0]}: {shown[kind][:600]}")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
