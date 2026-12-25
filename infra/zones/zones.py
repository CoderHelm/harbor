#!/usr/bin/env python3
"""The rules of every time zone, from the signed release of IANA, for the program and the database.

  zones.py check   says whether IANA has rules that zones.txt does not have. It only reads. Exit 1 when there are.
  zones.py write   makes zones.txt again and says in words what changed.

It needs gpg and zic of the machine it runs on. Nothing out of the archive is ever run: it is read as text.
"""

import io
import os
import re
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
from datetime import datetime, timedelta, timezone
from pathlib import Path
from zoneinfo import ZoneInfo

HERE = Path(__file__).resolve().parent
FILE = HERE.parents[1] / "crates/harbor-core/src/zones.txt"
FROM = "https://data.iana.org/time-zones/"
SIGNED_BY = "7E3792A9D8ACF7D633BC1588ED97E90E62AA7E34"
SOURCES = ["africa", "antarctica", "asia", "australasia", "europe", "northamerica", "southamerica", "etcetera", "backward"]
FIRST, LAST = datetime(1970, 1, 1, tzinfo=timezone.utc), datetime(2061, 1, 1, tzinfo=timezone.utc)
HEAD = """\
# The time zones of the world, made by infra/zones/zones.py. Do not change it by hand.
# Each line: a name, the hours from UTC, and then every moment in UTC when they change with what they are from then on.
# From 1970 to 2060. `A = B` is another name for the same place. The data is by IANA and in the public domain.
"""


class Bad(Exception):
    pass


def fetch(path):
    with urllib.request.urlopen(FROM + path, timeout=60) as answer:
        body = answer.read(20_000_001)
    if len(body) > 20_000_000:
        raise Bad(f"{path} is far larger than it should be.")
    return body


def signed(archive, signature):
    """The archive as it was signed by the one who signs the releases, or nothing."""
    with tempfile.TemporaryDirectory() as home:
        os.chmod(home, 0o700)
        (Path(home) / "archive").write_bytes(archive)
        (Path(home) / "signature").write_bytes(signature)
        gpg = ["gpg", "--homedir", home, "--batch", "--no-tty", "--no-autostart"]
        subprocess.run([*gpg, "--quiet", "--import", str(HERE / "iana-key.asc")], check=True, capture_output=True)
        said = subprocess.run([*gpg, "--status-fd", "1", "--verify", f"{home}/signature", f"{home}/archive"], capture_output=True, text=True)
        lines = [line.split()[1:] for line in said.stdout.splitlines() if line.startswith("[GNUPG:]")]
        good = any(line[0] == "GOODSIG" for line in lines)
        by = [line[-1] for line in lines if line[0] == "VALIDSIG"]
        if said.returncode or not good or by != [SIGNED_BY]:
            raise Bad("The release is not signed by the key in infra/zones/iana-key.asc. Do not use it before a person has found out why.")
    return archive


def newest():
    release = fetch("tzdb/version").decode("ascii").strip()
    if not re.fullmatch(r"20[0-9]{2}[a-z]{1,2}", release):
        raise Bad("IANA did not say what its newest release is.")
    name = f"releases/tzdata{release}.tar.gz"
    return release, signed(fetch(name), fetch(name + ".asc"))


def sources(release, archive):
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        text = {name: tar.extractfile(name).read().decode("utf-8") for name in [*SOURCES, "version"]}
    if text.pop("version").strip() != release:
        raise Bad(f"The archive says it is another release than {release}.")
    return text


def hours(offset):
    seconds = int(offset.total_seconds())
    sign, seconds = "-" if seconds < 0 else "+", abs(seconds)
    h, m, s = seconds // 3600, seconds // 60 % 60, seconds % 60
    return f"{sign}{h}" + (f":{m:02}" if m or s else "") + (f":{s:02}" if s else "")


def changes(zone):
    """Every change of the clock, to the second. No zone ever changed twice within twelve hours."""
    step, second = timedelta(hours=12), timedelta(seconds=1)
    at = lambda t: t.astimezone(zone).utcoffset()
    out, now, before = [hours(at(FIRST))], FIRST, at(FIRST)
    while now < LAST:
        then = min(now + step, LAST)
        after = at(then)
        if after != before:
            low, high = now, then
            while high - low > second:
                middle = low + timedelta(seconds=(high - low) // second // 2)
                low, high = (middle, high) if at(middle) == before else (low, middle)
            out += [high.strftime("%Y-%m-%dT%H:%M" + (":%S" if high.second else "")), hours(after)]
        now, before = then, after
    return " ".join(out)


def rules(text):
    """What every name stands for: its line, or the other name it has."""
    links = {}
    for lines in text.values():
        for line in lines.splitlines():
            words = line.split("#")[0].split()
            if words[:1] == ["Link"]:
                links[words[2]] = words[1]
    with tempfile.TemporaryDirectory() as folder:
        for name, lines in text.items():
            (Path(folder) / name).write_text(lines, encoding="utf-8")
        # With every change written out. The short form of some versions of zic is a week off where a rule begins late in a year.
        subprocess.run(["zic", "-b", "fat", "-d", f"{folder}/out", *(f"{folder}/{name}" for name in text)], check=True, capture_output=True)
        made = Path(folder) / "out"
        out = {}
        for path in sorted(p for p in made.rglob("*") if p.is_file()):
            name = path.relative_to(made).as_posix()
            to = links.get(name)
            while to in links:
                to = links[to]
            if to:
                out[name] = f"= {to}"
            else:
                with path.open("rb") as file:
                    out[name] = changes(ZoneInfo.from_file(file))
    return out


def read(text):
    lines = [line for line in text.splitlines() if line and not line.startswith("#")]
    return lines[0].split()[1], dict(line.split(" ", 1) for line in lines[1:])


def whole(found, name):
    line = found[name]
    return whole(found, line[2:]) if line.startswith("= ") else line.split()


def told(old, new, since):
    """One sentence for each change from a day on, with every zone it is about."""
    said = {}
    for name in sorted(new):
        if name not in old:
            said.setdefault("{} is new.", []).append(name)
            continue
        was, now = whole(old, name), whole(new, name)
        if was == now:
            continue
        moments = sorted({*was[1::2], *now[1::2]})
        on = lambda line, moment: [line[0], *(o for m, o in zip(line[1::2], line[2::2]) if m <= moment)][-1]
        days = [since, *(m for m in moments if m > since)]
        first = next((m for m in days if on(was, m) != on(now, m)), None)
        if first:
            said.setdefault(f"From {first} UTC {{}} is at {on(now, first)} hours from UTC and not at {on(was, first)}.", []).append(name)
    said.update({"{} is gone.": gone} if (gone := sorted(set(old) - set(new))) else {})
    return [sentence.format(", ".join(names)) for sentence, names in said.items()]


def main(asked):
    if asked not in ("check", "write"):
        raise Bad(__doc__)
    have, old = read(FILE.read_text(encoding="utf-8")) if FILE.exists() else ("", {})
    release, archive = newest()
    if release < have:
        raise Bad(f"IANA says its newest release is {release}, and zones.txt is from {have} already.")
    new = rules(sources(release, archive))
    ahead = told(old, new, datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M"))
    if asked == "write":
        ever = told(old, new, "1970-01-01T00:00") if old else []
        FILE.write_text(HEAD + f"release {release}\n" + "".join(f"{name} {line}\n" for name, line in sorted(new.items())), encoding="utf-8")
        print(f"zones.txt is from release {release} now.", *(ever or ["No rule has changed."]), sep="\n")
        return 0
    if ahead:
        print(f"IANA released {release} and Harbor has {have}:", *ahead, "Run infra/zones/zones.py write and bring the new zones.txt into main.", sep="\n")
        return 1
    print(f"Harbor has the rules of {release}." if release == have else f"Harbor has {have}. In {release} nothing changes from today on.")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(" ".join(sys.argv[1:])))
    except Bad as why:
        sys.exit(str(why))
