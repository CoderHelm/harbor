#!/usr/bin/env python3
"""Tells every error that Harbor logged in a story, and fails when a story did not say that it causes it.

  crates/harbor-proof/errors.py <a story and a line on each line> <a story, two numbers and words on each line>

Harbor goes on after an error it logs, and a story that only looks at the money would not notice. A story that breaks
something on purpose says itself, by `causes`, which words stand in the error and how often it comes. More or less
often than that fails as well, since something else broke then.
"""

import collections
import re
import sys


def read(path, parts):
    with open(path, errors="replace") as lines:
        return [line.rstrip("\n").split("\t", parts - 1) for line in lines]


def main():
    # A story can say the same again when it breaks the same thing again.
    least, most = collections.Counter(), collections.Counter()
    for story, low, high, words in read(sys.argv[2], 4):
        least[story, words] += int(low)
        most[story, words] += int(high)
    came, found, shown = collections.Counter(), collections.Counter(), {}
    for story, said in read(sys.argv[1], 2):
        said = re.sub(r"\x1b\[[0-9;]*m", "", said)
        # Words that are used up leave the line to others that stand in it too.
        cause = next((c for c in most if c[0] == story and c[1] in said and came[c] < most[c]), None)
        if cause:
            came[cause] += 1
            continue
        # The same error with another number or time is the same.
        kind = (story, re.sub(r"[0-9a-f-]{36}|\d+", "#", said))
        found[kind] += 1
        shown.setdefault(kind, said)
    print(f"== {came.total()} errors that a story caused on purpose")
    for (story, words), times in came.items():
        low, high = least[story, words], most[story, words]
        print(f"   {times} of {low if low == high else f'{low} to {high}'} in {story}: {words}")
    print(f"== {found.total()} errors that Harbor logged and no story caused")
    for kind, times in found.most_common():
        print(f"   {times} in {kind[0]}: {shown[kind][:600]}")
    few = [c for c in most if came[c] < least[c]]
    print(f"== {len(few)} errors that came less often than their story says")
    for c in few:
        print(f"   {came[c]} instead of {least[c]} in {c[0]}: {c[1]}")
    return 1 if found or few else 0


if __name__ == "__main__":
    sys.exit(main())
