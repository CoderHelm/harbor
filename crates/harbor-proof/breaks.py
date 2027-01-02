#!/usr/bin/env python3
"""Takes the lines in breaks.toml away, one at a time, in a copy of Harbor, and shows that the
stories beside each of them turn red.

  crates/harbor-proof/breaks.py --on server|aws   builds Harbor for each one, which takes hours
  crates/harbor-proof/breaks.py --on aws --only bucket   only the ones with this in their name
  crates/harbor-proof/breaks.py --on server --share 2/5   only the second of five parts of the list
  crates/harbor-proof/breaks.py --look            only looks whether every line is still there
  crates/harbor-proof/breaks.py --took <log> --run <number> --product <commit>   keeps what a run elsewhere showed
  crates/harbor-proof/breaks.py --list --product <commit>   prints when each break last ran, and whether that still counts

Every result is kept in a file outside the repository, PROOF_RESULTS or ~/.harbor-proof/breaks.jsonl.

A break with `program = "before"` is one of the program from before the update that tests/updated.rs
tells of, and Harbor as it is now runs beside it unbroken. One with `bucket` takes nothing away from
Harbor: the stand-in for the bucket does not keep what Harbor relies on. `says` is one pattern for all
stories of a break, or one for each of them under its name. One with `also` tells every story of that part too, and
names the others that turn red. One with `still_green` takes away only one of several lines that hold the same rule,
and its stories have to stay green.
"""

import argparse
import datetime
import hashlib
import json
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
KEPT = pathlib.Path(os.environ.get("PROOF_RESULTS", pathlib.Path.home() / ".harbor-proof/breaks.jsonl"))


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


FUNCTION = re.compile(r"CREATE (?:OR REPLACE )?FUNCTION ([\w.]+)\(")


def function_around(text, line):
    """The function of the database in which this line is, or None."""
    before = text.partition(line)[0]
    begun = list(FUNCTION.finditer(before))
    return None if not begun or re.search(r"\$\$\s*;", before[begun[-1].end() :]) else begun[-1][1]


def written_anew(root, path, line, name_of_file):
    """The later migration that writes the function anew in which this line is, or None. There the line does nothing."""
    name = "/migrations/" in path and function_around(name_of_file(root / path), line)
    if not name:
        return None
    later = [m for m in sorted((root / path).parent.glob("*.sql")) if m.name > pathlib.Path(path).name]
    return next((m.name for m in reversed(later) if name in FUNCTION.findall(name_of_file(m))), None)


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
    ended, said = run(harbor, home(story), story, on, before, bucket)
    return ended.get(story), said


def run(harbor, part, words, on, before=None, bucket=None):
    """Runs the stories of a part that have these words in their name. Gives whether each passed, and what was printed."""
    env = {**os.environ, "PROOF_HARBOR": str(harbor), "PROOF_PLACES": "12", "PROOF_PARTS": part, "PROOF_SHOW": "yes"}
    env.pop("PROOF_PATH", None)
    env.pop("PROOF_BEFORE", None)
    env.pop("PROOF_BUCKET", None)
    if bucket:
        env["PROOF_BUCKET"] = bucket
    if before:
        env["PROOF_BEFORE"] = str(before)
    if on == "aws":
        env["PROOF_PATH"] = "aws"
    done = subprocess.run([str(HERE / "run.sh"), words], cwd=ROOT, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    ended = re.findall(r"^test (\S+) \.\.\. (ok|FAILED)$", done.stdout, re.M)
    return {story: how == "ok" for story, how in ended}, done.stdout


def why(said, story):
    """What this story printed, and what went wrong if it failed. A run can tell others too, whose names go on after this one."""
    part = said.partition("\nfailures:\n")[2].partition("\nfailures:\n")[0] or said.partition("\nsuccesses:\n")[2].partition("\nsuccesses:\n")[0]
    own = part.partition(f"---- {story} stdout ----\n")[2]
    return re.split(r"^---- \S+ stdout ----$", own, maxsplit=1, flags=re.M)[0].strip()


def git(*ask):
    return subprocess.run(["git", "-C", str(ROOT), *ask], capture_output=True, text=True)


def print_of(b):
    """Changes whenever a break is written differently, so that a result of the older one no longer counts for it."""
    return hashlib.sha256(json.dumps(b, sort_keys=True).encode()).hexdigest()[:12]


def keep(b, story, result, run, product, at=None):
    KEPT.parent.mkdir(parents=True, exist_ok=True)
    at = at or datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="minutes")
    line = {"break": b["name"], "on": b["on"], "story": story, "result": result, "run": run, "product": product, "at": at, "as": print_of(b)}
    with open(KEPT, "a") as f:
        f.write(json.dumps(line) + "\n")


def took(breaks, log, on, run, product, at):
    """Keeps the results that a run on another machine printed."""
    rows = re.findall(r"^\| ([^|\n]+) \| (\w+) \| ([^|\n]+) \|$", pathlib.Path(log).read_text(errors="replace"), re.M)
    n = 0
    # Each row is printed when it is known, and all of them once more at the end.
    for name, story, result in dict.fromkeys(rows):
        for b in breaks:
            if b["name"] == name and b["on"] == on and story in b["stories"]:
                keep(b, story, result, run, product, at)
                n += 1
    print(f"{n} results kept in {KEPT}")
    return 0 if n else 1


def still_counts(b, kept, product):
    """Why a result says nothing about this product any more, or an empty string."""
    if kept.get("as") not in (None, print_of(b)):
        return "the break is written differently since"
    if kept["product"] == product:
        return ""
    if b.get("program") == "before" or not b.get("change"):
        return "ran on another commit"
    files = [c["file"] for c in b["change"]]
    # A later step of the database counts when it changes what the break takes a line from.
    of_the_database = [c for c in b["change"] if "/migrations/" in c["file"]]
    names = set()
    for c in of_the_database:
        text = git("show", f"{product}:{c['file']}").stdout
        names |= {function_around(text, c["line"])} - {None} | set(re.findall(r"\b[a-z]{4,}\.[a-z_]+\b(?=[ (])", c["line"]))
    steps = "crates/harbor-server/migrations"
    if of_the_database:
        for step in git("diff", "--name-only", kept["product"], product, "--", steps).stdout.split() if kept["product"] else []:
            if not names or any(re.search(rf"(FUNCTION|TABLE|INTO|UPDATE|ON) {re.escape(n)}\b", git("show", f"{product}:{step}").stdout) for n in names):
                files.append(step)
    if not kept["product"]:
        return "nobody knows on which commit"
    changed = git("diff", "--name-only", kept["product"], product, "--", *files)
    if changed.returncode:
        return "nobody knows what changed since"
    said = [pathlib.Path(f).name for f in changed.stdout.split()]
    return "changed since: " + ", ".join(said[:3]) + (f" and {len(said) - 3} more" if len(said) > 3 else "") if said else ""


def listed(breaks, product):
    """The list of all breaks: what the last run of each showed, and whether it still counts."""
    last = {}
    for line in KEPT.read_text().splitlines() if KEPT.exists() else []:
        k = json.loads(line)
        key = (k["break"], k["on"], k["story"])
        if key not in last or k["at"] >= last[key]["at"]:
            last[key] = k
    good, never, rows = 0, 0, []
    for n, b in enumerate(breaks, 1):
        ran = [last.get((b["name"], b["on"], s)) for s in b["stories"]]
        want = "still green, as it should be" if b.get("still_green") else "red"
        whys = [still_counts(b, k, product) if k else "never run" for k in ran]
        fine = all(k and k["result"] == want and not why for k, why in zip(ran, whys))
        good += fine
        never += not any(ran)
        for s, k, why in zip(b["stories"], ran, whys):
            when = f"{k['run'] or 'on a computer'}, {(k['product'] or 'unknown')[:8]}, {k['at'][:10]}" if k else ""
            rows.append(f"| {n} | {b['name']} | {b['on']} | {s} | {k['result'] if k else 'never run'} | {when} | {'yes' if k and k['result'] == want and not why else 'no'} | {why if k else ''} |")
    print(f"{len(breaks)} breaks. On {product[:8]}, {good} are proven, {len(breaks) - good} are not, and {never} of those never ran.\n")
    print("| | What is taken away | On | Story that has to notice | Last result | Run, commit, day | Counts | Why not |\n| --- | --- | --- | --- | --- | --- | --- | --- |")
    print("\n".join(rows))
    return 0


def main():
    with tempfile.TemporaryDirectory(prefix="harbor-before-") as folder:
        return show(pathlib.Path(folder))


def show(folder):
    ask = argparse.ArgumentParser()
    ask.add_argument("--on", choices=["server", "aws"])
    ask.add_argument("--share", default="1/1", help="2/5 is the second of five parts of the list")
    ask.add_argument("--look", action="store_true")
    ask.add_argument("--only", action="append", help="can be given more than once")
    ask.add_argument("--list", action="store_true")
    ask.add_argument("--took", help="the log of a run elsewhere")
    ask.add_argument("--run", default=os.environ.get("GITHUB_RUN_ID", ""))
    ask.add_argument("--product", default=os.environ.get("PROOF_PRODUCT", ""), help="the commit of Harbor that was broken")
    ask.add_argument("--at", help="when a run elsewhere took place")
    given = ask.parse_args()
    given.product = given.product or git("rev-parse", "HEAD").stdout.strip()
    if not given.look and not given.list and not given.on:
        ask.error("say --on server, --on aws or --look")
    breaks = tomllib.loads((HERE / "breaks.toml").read_text())["break"]
    breaks = [b for b in breaks if not given.only or any(only in b["name"] for only in given.only)]
    if given.list:
        return listed(breaks, given.product)
    if given.took:
        return took(breaks, given.took, given.on, given.run, given.product, given.at)
    lost = []
    older = program_before(folder) if any(b.get("program") == "before" for b in breaks) else None
    for b in breaks:
        root = older if b.get("program") == "before" else ROOT
        if gone := [c["file"] for c in b.get("change", []) if not (root / c["file"]).exists()]:
            lost.append(f"{b['name']}: there is no file {gone[0]}")
            continue
        for c in b.get("change", []):
            if later := written_anew(root, c["file"], c["line"], pathlib.Path.read_text):
                lost.append(f"{b['name']}: takes nothing away, since {later} writes that function anew")
        try:
            broken(b, root, pathlib.Path.read_text)
        except ValueError as e:
            lost.append(f"{b['name']}: {e}")
    for story in {s for b in breaks for s in b["stories"]}:
        if home(story) is None:
            lost.append(f"there is no story {story}")
    lost += [f"{b['name']}: nothing says why {s} turns red" for b in breaks if not b.get("still_green") for s in b["stories"] if not reason_wanted(b, s)]
    if lost:
        print("\n".join(lost))
        return 1
    if given.look:
        print(f"{len(breaks)} breaks, and every line and story is there")
        return 0

    mine = [b for b in breaks if b["on"] == given.on]
    share, of = map(int, given.share.split("/"))
    mine = mine[len(mine) * (share - 1) // of : len(mine) * share // of]
    if not mine:
        print("there is no such break")
        return 1
    rows, good = [], True

    def note(name, story, result, fine):
        nonlocal good
        good = good and fine
        rows.append(f"| {name} | {story} | {result} |")
        print(rows[-1], flush=True)
        for b in mine:
            if b["name"] == name and story in b["stories"]:
                keep(b, story, result, given.run, given.product)

    target = pathlib.Path(os.environ.get("PROOF_TARGET", ROOT / "target")) / "broken"
    copy = pathlib.Path(tempfile.mkdtemp(prefix="harbor-broken-"))
    try:
        # What is taken away can be a right in the template.
        os.environ["PROOF_TEMPLATE"] = str(copy)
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
        for part in sorted({b["also"] for b in mine if "also" in b}):
            ended, said = run(whole, part, "", given.on)
            for story in sorted(s for s, passed in ended.items() if not passed and s not in red_already):
                red_already.add(story)
                note("nothing taken away", story, "RED ALREADY", True)
                print(why(said, story), flush=True)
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
                if passed and b.get("still_green"):
                    note(b["name"], story, "still green, as it should be", True)
                    print(why(said, story)[-3000:], flush=True)
                elif passed is False and b.get("still_green"):
                    note(b["name"], story, "RED, ALTHOUGH ANOTHER LINE HOLDS THE RULE", False)
                    print(why(said, story)[-3000:], flush=True)
                elif passed is None:
                    note(b["name"], story, "DID NOT RUN", False)
                    print(said[-3000:], flush=True)
                elif passed:
                    note(b["name"], story, "STAYED GREEN", False)
                    print(why(said, story)[-3000:], flush=True)
                else:
                    reason = why(said, story)
                    fits = re.search(reason_wanted(b, story), reason) is not None
                    note(b["name"], story, "red" if fits else "RED FOR ANOTHER REASON", fits)
                    print(reason[-3000:], flush=True)
            if harbor is not None and "also" in b:
                ended, said = run(harbor, b["also"], "", given.on, was, b.get("bucket"))
                others = sorted(s for s, passed in ended.items() if not passed and s not in red_already and s not in b["stories"])
                note(b["name"], f"the others in {b['also']}", ("red too: " + ", ".join(others) if others else "none turns red") if ended else "DID NOT RUN", bool(ended))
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
