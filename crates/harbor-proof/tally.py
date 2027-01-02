#!/usr/bin/env python3
"""Counts the stories in tests/ against the logs of the jobs that ran them, so that a story no job
came to is as red as one that failed.

  crates/harbor-proof/tally.py <folder with a log for each job> [job=result ...]

A log is of the path in its name: money-server-links.log, money-aws-links.log.
"""

import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent
TEST = re.compile(r"^#\[(?:tokio::)?test(?:\([^\n]*\))?\]\n(?:#\[[^\n]*\]\n|///[^\n]*\n)*(?:async )?fn (\w+)\(", re.M)


# Files in tests/ that no job of the matrix tells yet, each with the reason. A name goes from here in the change that
# brings its file into the matrix.
NOT_YET = {
    "restored_list": "waits for the list of who was charged since the copy, and has to pass before the first release.",
    "restored_refunds": "waits until Harbor finds what was given back since the copy, and has to pass before the first release.",
    "unread": "waits until a notice that names no payment stops only the first press of a person.",
    "day_by_hand": "waits until a person can give the last billed day.",
    "provider_knows": "waits until Harbor asks the provider which payments it has.",
}


def meant_for(path, part, story):
    """Whether run.sh tells a story on this path. It says there why some are only for one."""
    if part in NOT_YET:
        return False
    if path == "aws":
        return part not in ("teams", "updated", "parts", "carried") and not any(word in story for word in ("power_was_cut", "the_preview_did_not_show", "at_stripe", "server_is_stopped", "on_a_disk"))
    return part not in ("functions", "stopped", "unread", "rights")


def there_are():
    all_of_them = {}
    for file in sorted((HERE / "tests").glob("*.rs")):
        text = file.read_text()
        stories = TEST.findall(text)
        if not stories or len(set(stories)) != len(stories) or len(stories) != len(re.findall(r"^\s*#\[(?:tokio::)?test", text, re.M)):
            raise SystemExit(f"The stories in {file.name} cannot be counted")
        for path in ("server", "aws"):
            for story in stories:
                if meant_for(path, file.stem, story):
                    all_of_them[f"{path} {file.stem}::{story}"] = None
    return all_of_them


def ran(folder, stories):
    """Writes down beside each story how it ended. One that ran twice has to pass both times."""
    strangers = []
    for log in sorted(folder.rglob("money-*.log")):
        path, part = log.name.split("-")[1], None
        for line in log.read_text(errors="replace").splitlines():
            if starts := re.search(r"Running (?:unittests )?(\S+)\.rs ", line):
                part = pathlib.PurePath(starts[1]).name
            elif ended := re.match(r"test (\w+)(?: - should panic)? \.\.\. (ok|FAILED|ignored)", line):
                name = f"{path} {part}::{ended[1]}"
                if name not in stories:
                    strangers.append(name)
                elif ended[2] != "ignored" and stories[name] != "FAILED":
                    stories[name] = ended[2]
    return strangers


def main():
    folder, jobs = pathlib.Path(sys.argv[1]), sys.argv[2:]
    stories = there_are()
    strangers = ran(folder, stories)
    failed = [s for s, how in stories.items() if how == "FAILED"]
    left_out = [s for s, how in stories.items() if how is None]
    passed = len(stories) - len(failed) - len(left_out)
    broken = [j for j in jobs if not j.endswith("=success")]
    for what, names in (("failed", failed), ("left out", left_out), ("not known", strangers), ("job", broken)):
        for name in names:
            print(f"{what}: {name}")
    for part, why in NOT_YET.items():
        print(f"not in this count: {part}, {len(TEST.findall((HERE / 'tests' / f'{part}.rs').read_text()))} stories, {why}")
    bad = failed or left_out or strangers or broken or not stories
    print(
        f"{'NOT PROVEN' if bad else 'PROVEN'}. Stories: {len(stories)}. Ran: {passed + len(failed)}. Passed: {passed}. "
        f"Failed: {len(failed)}. Left out: {len(left_out)}. Jobs that did not end well: {len(broken)}."
    )
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
