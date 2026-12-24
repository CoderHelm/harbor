#!/usr/bin/env python3
"""Takes the lines in breaks.toml away, one at a time, in a copy of Harbor, and shows that the
stories beside each of them turn red.

  crates/harbor-proof/breaks.py --on server|aws   builds Harbor for each one, which takes hours
  crates/harbor-proof/breaks.py --on aws --only bucket   only the ones with this in their name
  crates/harbor-proof/breaks.py --look            only looks whether every line is still there

A break with `program = "before"` is one of the program from before the update that tests/updated.rs
tells of, and Harbor as it is now runs beside it unbroken. One with `bucket` takes nothing away from
Harbor: the stand-in for the bucket does not keep what Harbor relies on. `says` is one pattern for all
stories of a break, or one for each of them under its name.
"""

import argparse
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
CARGO = os.environ.get("CARGO", "cargo")


def without(text, change):
    """The text with the change made. The line has to be there once, or nobody knows what was broken."""
    times = text.count(change["line"])
    if times != 1:
        raise ValueError(f"{change['file']} has this line {times} times: {change['line'].strip()[:90]}")
    return text.replace(change["line"], change["instead"])


def broken(breaks, root, name_of_file):
    """What each file of a break says once it is broken."""
    files = {}
    for change in breaks.get("change", []):
        path = change["file"]
        before = files.get(path) or name_of_file(root / path)
        files[path] = without(before, change)
    return files


def build(copy, target, on):
    # Migrations are read while this file is compiled, and cargo does not watch them.
    (copy / "crates/harbor-server/src/db.rs").touch()
    ask = [CARGO, "build", "--locked", "-p", "harbor-server", "--bin", "harbor"]
    if on == "aws":
        ask += ["--features", "aws"]
    done = subprocess.run(ask, cwd=copy, env={**os.environ, "CARGO_TARGET_DIR": str(target)}, capture_output=True, text=True)
    if done.returncode:
        print(done.stderr[-4000:])
        return None
    return target / "debug/harbor"


def program_before(folder):
    """Harbor from before the update, for the breaks that are in it."""
    subprocess.run([str(HERE / "before.sh"), str(folder)], check=True)
    return folder


def home(story):
    """The file in tests/ that tells this story, or None."""
    return next((t.stem for t in sorted((HERE / "tests").glob("*.rs")) if f"async fn {story}(" in t.read_text()), None)


def reason_wanted(b, story):
    return b["says"] if isinstance(b["says"], str) else b["says"].get(story)


def tell(harbor, story, on, before=None, bucket=None):
    """Runs one story with this Harbor, and gives whether it passed and what it printed."""
    env = {**os.environ, "PROOF_HARBOR": str(harbor), "PROOF_PLACES": "12", "PROOF_PARTS": home(story)}
    env.pop("PROOF_PATH", None)
    env.pop("PROOF_BEFORE", None)
    env.pop("PROOF_BUCKET", None)
    if bucket:
        env["PROOF_BUCKET"] = bucket
    if before:
        env["PROOF_BEFORE"] = str(before)
    if on == "aws":
        env["PROOF_PATH"] = "aws"
    done = subprocess.run([str(HERE / "run.sh"), story], cwd=ROOT, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    ended = re.findall(rf"^test {story} \.\.\. (ok|FAILED)$", done.stdout, re.M)
    if len(ended) != 1:
        return None, done.stdout
    return ended[0] == "ok", done.stdout


def why(said, story):
    """What this story says went wrong. A run can tell others too, whose names go on after this one."""
    part = said.partition("\nfailures:\n")[2].partition("\nfailures:\n")[0]
    own = part.partition(f"---- {story} stdout ----\n")[2]
    return re.split(r"^---- \S+ stdout ----$", own, maxsplit=1, flags=re.M)[0].strip()


def main():
    with tempfile.TemporaryDirectory(prefix="harbor-before-") as folder:
        return show(pathlib.Path(folder))


def show(folder):
    ask = argparse.ArgumentParser()
    ask.add_argument("--on", choices=["server", "aws"])
    ask.add_argument("--look", action="store_true")
    ask.add_argument("--only", default="")
    given = ask.parse_args()
    if not given.look and not given.on:
        ask.error("say --on server, --on aws or --look")
    breaks = tomllib.loads((HERE / "breaks.toml").read_text())["break"]
    breaks = [b for b in breaks if given.only in b["name"]]
    lost = []
    older = program_before(folder) if any(b.get("program") == "before" for b in breaks) else None
    for b in breaks:
        try:
            broken(b, older if b.get("program") == "before" else ROOT, pathlib.Path.read_text)
        except ValueError as e:
            lost.append(f"{b['name']}: {e}")
    for story in {s for b in breaks for s in b["stories"]}:
        if home(story) is None:
            lost.append(f"there is no story {story}")
    lost += [f"{b['name']}: nothing says why {s} turns red" for b in breaks for s in b["stories"] if not reason_wanted(b, s)]
    if lost:
        print("\n".join(lost))
        return 1
    if given.look:
        print(f"{len(breaks)} breaks, and every line and story is there")
        return 0

    mine = [b for b in breaks if b["on"] == given.on]
    if not mine:
        print("there is no such break")
        return 1
    rows, good = [], True

    def note(name, story, result, fine):
        nonlocal good
        good = good and fine
        rows.append(f"| {name} | {story} | {result} |")
        print(rows[-1], flush=True)

    target = pathlib.Path(os.environ.get("PROOF_TARGET", ROOT / "target")) / "broken"
    copy = pathlib.Path(tempfile.mkdtemp(prefix="harbor-broken-"))
    try:
        shutil.copytree(ROOT, copy, dirs_exist_ok=True, ignore=shutil.ignore_patterns("target", "node_modules", ".git"))
        whole = build(copy, target, given.on)
        if whole is None:
            print("Harbor could not be built as it is")
            return 1
        # One that is red already shows nothing when it is red with a line taken away.
        red_already = set()
        for story in sorted({s for b in mine for s in b["stories"]}):
            passed, said = tell(whole, story, given.on)
            note("nothing taken away", story, {True: "green", False: "RED ALREADY", None: "DID NOT RUN"}[passed], passed is True)
            if not passed:
                red_already.add(story)
                print(why(said, story) or said[-3000:], flush=True)
        for b in mine:
            of_before = b.get("program") == "before"
            root = older if of_before else copy
            files = broken(b, root, pathlib.Path.read_text)
            before = {path: (root / path).read_text() for path in files}
            for path, text in files.items():
                (root / path).write_text(text)
            harbor = build(copy, target, given.on)
            was = build(older, target.with_name("broken-before"), given.on) if of_before else None
            if of_before and was is None:
                harbor = None
            for story in b["stories"]:
                if harbor is None:
                    note(b["name"], story, "DID NOT COMPILE", False)
                    continue
                if story in red_already:
                    note(b["name"], story, "says nothing, it was red already", False)
                    continue
                passed, said = tell(harbor, story, given.on, was, b.get("bucket"))
                if passed is None:
                    note(b["name"], story, "DID NOT RUN", False)
                    print(said[-3000:], flush=True)
                elif passed:
                    note(b["name"], story, "STAYED GREEN", False)
                else:
                    reason = why(said, story)
                    fits = re.search(reason_wanted(b, story), reason) is not None
                    note(b["name"], story, "red" if fits else "RED FOR ANOTHER REASON", fits)
                    print(reason[-3000:], flush=True)
            for path, text in before.items():
                (root / path).write_text(text)
    finally:
        shutil.rmtree(copy, ignore_errors=True)
        table = "\n".join(["| What was taken away | Story | Result |", "| --- | --- | --- |", *rows]) + "\n"
        print(table)
        if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
            with open(summary, "a") as f:
                f.write(table)
    return 0 if good else 1


if __name__ == "__main__":
    sys.exit(main())
