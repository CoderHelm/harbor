#!/usr/bin/env python3
"""Reads what the database wrote about transactions that waited for each other.

  docker logs <database> 2>&1 | crates/harbor-proof/waits.py

Every pair of which one was stopped is told in full. Whoever waited longer than a second and then went on is counted by
the table that was held, with the longest wait. Many stories hold a payer on purpose, so a wait is no fault by itself.
Each wait of three seconds or more is told with its story, since somebody at the desk would feel it.
"""

import collections
import re
import sys

ENTRY = re.compile(r"^\S+ \S+ \S+ \[(\d+)\] (\w+): +(.*)$")
WAITS = re.compile(r"process \d+ (still waiting for|acquired) (\w+) on (\w+) .* after ([\d.]+) ms")
HELD = re.compile(r'(?:tuple \([\d,]+\) in|of) relation "?(\w+)"?')


def entries(lines):
    """Each message with the story it is of and what the database added: who held it, where, and the statement."""
    whole = {}
    last = None
    story = "before the first story"
    for line in lines:
        m = ENTRY.match(line)
        if not m:
            if last and last in whole:
                whole[last].append(line.strip())
            continue
        last, kind, text = m.groups()
        if kind in ("DETAIL", "HINT", "CONTEXT", "STATEMENT", "QUERY") and last in whole:
            whole[last].append(f"{kind}: {text}")
            continue
        if text.startswith("story: "):
            story = text.removeprefix("story: ")
            continue
        if last in whole:
            yield whole.pop(last)
        whole[last] = [text, f"STORY: {story}"]
    yield from whole.values()


def main():
    stopped, waited, never, felt = [], collections.defaultdict(list), collections.Counter(), []
    for entry in entries(line.rstrip("\n") for line in sys.stdin):
        if "deadlock detected" in entry[0]:
            stopped.append(entry)
        # Harbor waits ten seconds at most, and then this is all that is written down.
        if "due to lock timeout" in entry[0]:
            felt.append((10.0, "a lock it never got", " ".join(entry)))
        m = WAITS.search(entry[0])
        if not m:
            continue
        what, _, on, ms = m.groups()
        text = " ".join(entry)
        held = HELD.search(text)
        held = held[1] if held else on
        # A row that is written by the way counts by itself, wherever the wait began.
        if re.search(r"\bowing", text) and held != "owing":
            held += ", on the way to owing"
        if what == "acquired":
            waited[held].append(float(ms))
            if float(ms) >= 3000:
                felt.append((float(ms) / 1000, held, text))
        else:
            never[held] += 1

    print(f"== {len(stopped)} transactions were stopped because two waited for each other")
    for entry in stopped:
        print("\n".join(entry), end="\n\n")
    print(f"== {sum(never.values())} waited longer than a second for what another held")
    for held, many in never.most_common():
        went_on = waited[held]
        print(f"   {many:5} {held}: {len(went_on)} went on, the longest after {max(went_on, default=0) / 1000:.1f} seconds")
    print(f"== {len(felt)} waited three seconds or longer")
    for seconds, held, text in sorted(felt, reverse=True):
        print(f"   {seconds:.1f} seconds for {held}: {text[:900]}")


if __name__ == "__main__":
    main()
