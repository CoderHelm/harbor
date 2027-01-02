"""Looks for new Harbor releases every hour, and applies one when an admin asks or the install is set to update itself.

An update is a CloudFormation change set of this same stack, applied with the deploy
role. CloudFormation watches the failing alarm for ten minutes and takes the update
back by itself if it goes off.

It also looks at what only AWS and the internet can say about the install, for the setup
guide in Harbor: whether the address answers, whether alarms reach anybody, and the backups.
And it sets up the domain that email to members comes from, when an administrator asks.
"""
import base64
import datetime
import hashlib
import http.client
import json
import os
import re
import ssl
import threading
import time
import urllib.error
import urllib.request
import zoneinfo

import boto3

s3 = boto3.client("s3")
stacks = boto3.client("cloudformation")
STATUS = "updates/status.json"
INSTALL = "updates/install.json"
# The newest release Harbor ever saw signed. Apart from the status, so that a damaged status forgets nothing.
SEEN = "updates/seen.json"
LATEST = "https://github.com/CoderHelm/harbor/releases/latest/download/latest.json"
FROM = "https://github.com/CoderHelm/harbor/releases/download/"
BUSY = "_IN_PROGRESS"

# A release goes in only when all of this holds. Anything else, and any doubt or error on the way, refuses it:
# - the certificate is signed by an authority named here, on P-384, and by nobody else
# - it is a certificate for signing code, not an authority of its own, with no part twice and none that is not understood
# - it names exactly this workflow on the tag of exactly this version, and nothing more, and GitHub is who said so
# - a push of that tag to this repository started it. The name of a workflow says where its file is, and not who ran it
# - its key, on P-256, signed the list of files, and what is said about the release and the template are on that list
# - every number and length stands in the one form DER allows, and nothing follows it
# The authority is "sigstore-intermediate" from trusted_root.json in github.com/sigstore/root-signing, good until October 2031.
# Before it changes, a release adds the new key here. See infra/releases/README.md.
SOURCE = "https://github.com/CoderHelm/harbor"
SIGNER = f"{SOURCE}/.github/workflows/release.yml@refs/tags/"
# What GitHub calls the repository for itself. It stays, also when somebody else takes over the name.
REPOSITORY = "1506397005"
TOLD_BY = "https://token.actions.githubusercontent.com"
AUTHORITIES = [bytes.fromhex(
    "04f11552ff2b07f8d3afb836723c866d8a581417d3656ab62901df473f5bc1047d54e4257becb492eecd19887e2713b1ef"
    "ee9b52e8bbef47f49393bf7c2d580cccb949e077887c5ded1d269ec4b718a52012af5912d0dfd1801273ffd8d60a25e7")]


def number(version):
    found = re.fullmatch(r"v([0-9]{1,9})\.([0-9]{1,9})\.([0-9]{1,9})", version if isinstance(version, str) else "")
    return tuple(int(n) for n in found.groups()) if found else None


class OnlyHttps(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, reply, code, why, headers, to):
        if not to.startswith("https://"):
            raise ValueError("GitHub sent Harbor to an address without encryption, so Harbor didn't follow it.")
        return super().redirect_request(request, reply, code, why, headers, to)


web = urllib.request.build_opener(OnlyHttps)


def fetch(url, limit, seconds=60):
    """The whole file, or an error once `seconds` are over. In a thread, because the timeout of a request only counts from one byte to the next."""
    got = []

    def ask():
        try:
            with web.open(url, timeout=20) as reply:
                got.append(reply.read(limit + 1))
        except Exception as error:
            got.append(error)
    thread = threading.Thread(target=ask, daemon=True)
    thread.start()
    thread.join(seconds)
    if not got:
        raise TimeoutError("GitHub took too long to answer.")
    if isinstance(got[0], Exception):
        raise got[0]
    if len(got[0]) > limit:
        raise ValueError("The release file is larger than it should be.")
    return got[0]


def signed_release(version, body=None):
    """What latest.json says about a release, once the list of files that its own workflow signed was found to name it."""
    files, day = signed_files(version)
    body = body or fetch(f"{FROM}{version}/latest.json", 20_000)
    if files.get("latest.json") != hashlib.sha256(body).hexdigest():
        raise ValueError(f"The list of releases isn't the one that was signed with {version}, so Harbor didn't use it.")
    found = json.loads(body)
    if found["version"] != version:
        raise ValueError(f"The files of {version} are of another release, so Harbor didn't use them.")
    return {**found, "sha256": files.get("harbor.json"), "program": files.get("harbor.zip"), "signed": day}


def leading_to(shown, known):
    """The release that brings the key of the newest one. Nothing `shown` here was checked, so it only gives the name of a version.

    `through` names, for each older key, the last release that was signed with it. That release has to pass the whole check by itself."""
    newest, named = shown["version"], shown.get("through")
    says = lambda why: ValueError(f"The signature of {newest} is not the one of Harbor's releases, and {why}. Nothing was changed. If this lasts longer than a day, ask an AWS administrator to update Harbor once with the newest installer.")
    named = [v for v in (named.get(hashlib.sha256(key).hexdigest()) for key in AUTHORITIES) if number(v)] if isinstance(named, dict) else []
    if not named:
        raise says("GitHub names no release that leads to it")
    version = max(named, key=number)
    if number(version) < number(known) or not newer({"version": version}):
        raise says(f"{version}, which should lead to it, is not newer than what Harbor knows")
    try:
        return signed_release(version)
    except ValueError as error:
        raise says(f"{version}, which should lead to it, didn't pass the check either") from error


def latest(seen=None):
    """The newest release, or the one that leads to it. All that is said about it comes from files that its own workflow signed. `seen` is the newest one Harbor ever saw."""
    body = fetch(LATEST, 20_000)
    # Until the signature was checked this is only the place to look, and nobody is shown it.
    shown = json.loads(body)
    version = shown.get("version") if isinstance(shown, dict) else None
    if not number(version):
        raise ValueError("Harbor couldn't read the list of releases.")
    # An old release is signed as well. Somebody could show it again to keep Harbor on it, or to hide a newer one.
    known = max("v0.0.0", seen, os.environ["VERSION"], key=lambda v: number(v) or (0, 0, 0))
    leads = False
    try:
        found = signed_release(version, body)
    except UnknownSignature:
        found = leading_to(shown, known)
        leads = True
    version = found["version"]
    if number(version) < number(known):
        raise ValueError(f"GitHub shows {version} as the newest release, but Harbor already knows {known}. Harbor never goes back to an older release.")
    # Releases that were skipped count too: their steps and their restart come with this one.
    running = number(os.environ["VERSION"]) or (0, 0, 0)
    minutes = sum(m for v, m in (found.get("minutes") or {}).items() if (number(v) or running) > running and type(m) is int)
    restarts = [s for v, s in (found.get("restarts") or {}).items() if (number(v) or running) > running and type(s) is int]
    more = "\n\nHarbor couldn't check the newest release yet. It looks again within an hour after this update." if leads else ""
    return {"version": version, "signed": found["signed"], "minutes": minutes, "sha256": found["sha256"], "program": found["program"], "notes": str(found.get("notes", ""))[:4000] + more, "restart_seconds": max(restarts, default=None), "leads": leads}


class Curve:
    """Checks ECDSA signatures. Python on Lambda brings nothing for it, and there is no secret in checking one."""

    def __init__(self, p, b, n, x, y):
        self.p, self.b, self.n, self.base, self.size = p, b, n, (x, y), (p.bit_length() + 7) // 8

    def add(self, one, two):
        if one is None or two is None:
            return one or two
        (x1, y1), (x2, y2), p = one, two, self.p
        if x1 == x2 and (y1 + y2) % p == 0:
            return None
        slope = ((3 * x1 * x1 - 3) * pow(2 * y1, -1, p) if one == two else (y2 - y1) * pow(x2 - x1, -1, p)) % p
        x = (slope * slope - x1 - x2) % p
        return x, (slope * (x1 - x) - y1) % p

    def times(self, k, point):
        total = None
        while k:
            if k & 1:
                total = self.add(total, point)
            point, k = self.add(point, point), k >> 1
        return total

    def signed(self, key, digest, signature):
        """Whether the holder of this key, an uncompressed point, signed what has this digest."""
        if len(key) != 1 + 2 * self.size or key[0] != 4:
            return False
        x, y = (int.from_bytes(part) for part in (key[1:1 + self.size], key[1 + self.size:]))
        if max(x, y) >= self.p or (y * y - x * x * x + 3 * x - self.b) % self.p:
            return False
        r, s = (whole_number(number) for _, _, number in inside(signature))
        if not (0 < r < self.n and 0 < s < self.n):
            return False
        # The digests used here are as long as the curve's numbers.
        e, w = int.from_bytes(digest), pow(s, -1, self.n)
        at = self.add(self.times(e * w % self.n, self.base), self.times(r * w % self.n, (x, y)))
        return at is not None and at[0] % self.n == r


P256 = Curve(
    0xffffffff00000001000000000000000000000000ffffffffffffffffffffffff, 0x5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b,
    0xffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551, 0x6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296,
    0x4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5)
P384 = Curve(
    0xfffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffff0000000000000000ffffffff,
    0xb3312fa7e23ee7e4988e056be3f82d19181d9c6efe8141120314088f5013875ac656398d8a2ed19d2a85c8edd3ec2aef,
    0xffffffffffffffffffffffffffffffffffffffffffffffffc7634d81f4372ddf581a0db248b0a77aecec196accc52973,
    0xaa87ca22be8b05378eb1c71ef320ad746e1d3b628ba79b9859f741e082542a385502f25dbf55296c3a545e3872760ab7,
    0x3617de4a96262c6f5d9e98bf9292dc29f8f41dbd289a147ce9da3113b5f0b8c00a60b1ce1d7e819d7a431d7c90ea0e5f)


def pieces(data):
    """The values that stand one after another in DER: kind, content, and the whole with its head."""
    found, at = [], 0
    while at < len(data):
        kind, size, start = data[at], data[at + 1], at + 2
        if size >= 0x80:
            start += size - 0x80
            size = int.from_bytes(data[at + 2:start])
            if size < 0x80 or data[at + 2] == 0:
                raise ValueError("a length that is not in its shortest form")
        if start + size > len(data):
            raise ValueError("cut off")
        found.append((kind, data[start:start + size], data[at:start + size]))
        at = start + size
    return found


def one(data, wanted):
    """What is in the only value there is, which has to be of this kind."""
    (kind, content, _), = pieces(data)
    if kind != wanted:
        raise ValueError("another kind of value")
    return content


def inside(data):
    return pieces(one(data, 0x30))


def whole_number(data):
    value = one(data, 2)
    if not value or (len(value) > 1 and value[0] == 0 and value[1] < 0x80):
        raise ValueError("a number that is not in its shortest form")
    return int.from_bytes(value, signed=True)


def bits(data):
    value = one(data, 3)
    if value[0] != 0:
        raise ValueError("not whole bytes")
    return value[1:]


KEY_P256 = bytes.fromhex("301306072a8648ce3d020106082a8648ce3d030107")
SHA384 = bytes.fromhex("300a06082a8648ce3d040303")
YES = bytes.fromhex("0101ff")
SIGNS = bytes.fromhex("03020780")
CODE = bytes.fromhex("300a06082b06010505070303")
USES, NAMES, AUTHORITY_ITSELF, PURPOSE = (bytes.fromhex(f"551d{n}") for n in ("0f", "11", "13", "25"))
# What Sigstore writes down about a run, by the last number: github.com/sigstore/fulcio, docs/oid-info.md.
RUN = bytes.fromhex("2b0601040183bf3001")


def extensions(fields):
    """What a certificate says about itself. Each part once, and those it calls critical have to be known here."""
    says, listed = {}, [content for kind, content, _ in fields if kind == 0xa3]
    if len(listed) != 1:
        raise ValueError("no extensions")
    for _, _, whole in inside(listed[0]):
        name, *critical, value = (part for _, _, part in inside(whole))
        name = one(name, 6)
        if critical not in ([], [YES]) or (critical and name not in (USES, NAMES, AUTHORITY_ITSELF, PURPOSE)) or name in says:
            raise ValueError("an extension that is not understood")
        says[name] = one(value, 4)
    return says


def holds(sums, bundle, version):
    bundle = json.loads(bundle)
    leaf = base64.b64decode(bundle["verificationMaterial"]["certificate"]["rawBytes"], validate=True)
    (_, _, body), (_, _, how), (_, _, seal) = inside(leaf)
    if how != SHA384 or not any(P384.signed(key, hashlib.sha384(body).digest(), bits(seal)) for key in AUTHORITIES):
        return False
    fields = inside(body)
    # Version 3, a number, how it is signed, by whom, from when to when, for whom, the key, and what it says about itself.
    if fields[0][2] != bytes.fromhex("a003020102") or fields[2][2] != SHA384 or len(fields) != 8:
        return False
    (_, _, kind), (_, _, key) = inside(fields[6][2])
    says = extensions(fields)
    # An empty list there says that it is no authority.
    if kind != KEY_P256 or says.get(AUTHORITY_ITSELF, b"\x30\x00") != b"\x30\x00" or says[USES] != SIGNS or says[PURPOSE] != CODE:
        return False
    if [(kind, value) for kind, value, _ in inside(says[NAMES])] != [(0x86, f"{SIGNER}{version}".encode())]:
        return False
    run = {8: TOLD_BY, 12: SOURCE, 14: f"refs/tags/{version}", 15: REPOSITORY, 20: "push"}
    if any(one(says[RUN + bytes([what])], 12) != wanted.encode() for what, wanted in run.items()):
        return False
    return P256.signed(bits(key), hashlib.sha256(sums).digest(), base64.b64decode(bundle["messageSignature"]["signature"], validate=True))


def signed_by_release(sums, bundle, version):
    """Whether Harbor's release workflow signed this list of files for this version. What cannot be read was not signed."""
    try:
        return holds(sums, bundle, version) is True
    except Exception:
        return False


def day_signed(bundle):
    """The day the certificate begins, which lives for ten minutes. Only asked once the signature was checked."""
    leaf = base64.b64decode(json.loads(bundle)["verificationMaterial"]["certificate"]["rawBytes"])
    kind, text, _ = inside(inside(inside(leaf)[0][2])[4][2])[0]
    return datetime.datetime.strptime(text.decode(), "%y%m%d%H%M%SZ" if kind == 0x17 else "%Y%m%d%H%M%SZ").date().isoformat()


class UnknownSignature(ValueError):
    """Not signed by the release workflow, or with a key that came after this program."""


def signed_files(version):
    """The hash of each file of a release, from the list that its own workflow signed, and the day it did."""
    at = f"{FROM}{version}"
    try:
        sums, bundle = fetch(f"{at}/SHA256SUMS", 20_000), fetch(f"{at}/SHA256SUMS.sigstore.json", 100_000)
    except urllib.error.HTTPError as error:
        if error.code != 404:
            raise
        raise ValueError(f"{version} is not signed. Nothing was changed.") from error
    if not signed_by_release(sums, bundle, version):
        raise UnknownSignature
    return {name: hashed for hashed, name in re.findall(r"^([0-9a-f]{64})  (\S+)$", sums.decode(), re.M)}, day_signed(bundle)


class StorageTrouble(RuntimeError):
    """What Harbor wrote down before is not known now, so nothing is written over it."""


def read(key):
    """What was written there. Nothing, when there is no such file or it is damaged."""
    try:
        body = s3.get_object(Bucket=os.environ["FILES"], Key=key)["Body"].read()
    except Exception as error:
        if getattr(error, "response", {}).get("Error", {}).get("Code") == "NoSuchKey":
            return {}
        raise StorageTrouble(f"{key} could not be read: {error}") from error
    try:
        found = json.loads(body)
    except (ValueError, RecursionError):
        return {}
    return found if isinstance(found, dict) else {}


def read_status():
    return read(STATUS)


def seen_before(status):
    return max("v0.0.0", read(SEEN).get("version"), status.get("seen"), key=lambda v: number(v) or (0, 0, 0))


def remember(version):
    """Compared with the file itself, because an install from before it has the number only in its status."""
    if number(version) > (number(read(SEEN).get("version")) or (0, 0, 0)):
        s3.put_object(Bucket=os.environ["FILES"], Key=SEEN, Body=json.dumps({"version": version}).encode(), ContentType="application/json")


# AWS takes no update of a stack in this state.
STUCK = "UPDATE_ROLLBACK_FAILED"
HALFWAY = "AWS couldn't undo the last update completely. Harbor keeps running, but you can't update it yet. Ask an AWS administrator to choose Continue update rollback in CloudFormation."


def stack():
    return stacks.describe_stacks(StackName=os.environ["STACK"])["Stacks"][0]


def now():
    return datetime.datetime.now(datetime.timezone.utc)


def write_status(**changes):
    status = {**read_status(), "running": os.environ["VERSION"], "checked_at": now().isoformat(timespec="seconds"), **changes}
    s3.put_object(Bucket=os.environ["FILES"], Key=STATUS, Body=json.dumps(status).encode(), ContentType="application/json")
    return status


def say(**changes):
    """Like write_status, for a run that started nothing. Another run may have started an update meanwhile, and that one is what counts."""
    status = read_status()
    return status if status.get("state") == "updating" else write_status(**changes)


def newer(release):
    return bool(release) and number(release["version"]) > (number(os.environ["VERSION"]) or (0, 0, 0))


def window_is_open(moment=None):
    local = (moment or now()).astimezone(zoneinfo.ZoneInfo(os.environ["TIMEZONE"]))
    day = os.environ["DAY"]
    return local.hour == int(os.environ["HOUR"]) and day in ("daily", local.strftime("%a").lower())


def apply(release, wanted=None):
    """`wanted` is what a person asked for. Without it, Harbor updates by itself."""
    current = stack()
    if BUSY in current["StackStatus"]:
        return say(state="busy", detail="Another change is in progress. Try again when it is finished.")
    if current["StackStatus"] == STUCK:
        return say(state="stuck", detail=HALFWAY)
    if release["minutes"] > LONGEST:
        raise NeedsRights(needs_time(release["minutes"]))
    body = fetch(f"{FROM}{release['version']}/harbor.json", 900_000)
    if hashlib.sha256(body).hexdigest() != release["sha256"]:
        raise ValueError("The downloaded release isn't the one that was signed. Nothing was changed.")
    # The program too, before the stack changes. The template takes it from there, and a wrong one would only be found halfway.
    program = fetch(f"{FROM}{release['version']}/harbor.zip", 150_000_000, seconds=120)
    if hashlib.sha256(program).hexdigest() != release["program"]:
        raise ValueError("The downloaded program isn't the one that was signed. Nothing was changed.")
    s3.put_object(Bucket=os.environ["RELEASE"], Key=f"{release['version']}/harbor.zip", Body=program)
    key = f"{release['version']}/harbor.json"
    s3.put_object(Bucket=os.environ["RELEASE"], Key=key, Body=body)
    url = f"https://{os.environ['RELEASE']}.s3.{os.environ['AWS_REGION']}.amazonaws.com/{key}"
    has = {p["ParameterKey"] for p in current.get("Parameters", [])}
    takes = [p["ParameterKey"] for p in stacks.get_template_summary(TemplateURL=url)["Parameters"]]
    # Settings stay as they are. One that is new in this release takes its default.
    change(f"harbor-{release['version'].replace('.', '-')}", current, [{"ParameterKey": p, "UsePreviousValue": True} for p in takes if p in has], lambda: begin(release, wanted), TemplateURL=url)


def begin(release, wanted):
    """Written before AWS starts, so that a run that ends right after it leaves a trace. Gives back how to put the status right if AWS doesn't start."""
    before = read_status()
    if before.get("state") == "updating":
        raise RuntimeError("Another run started an update first.")
    # A person who presses Update has looked at it, so the count begins again.
    tries = {"version": release["version"], "count": 1 if wanted else tried(release, before) + 1}
    mine = {"state": "updating", "target": release["version"], "by": str(wanted.get("by", "An admin"))[:200] if wanted else "Automatic", "detail": "", "request": wanted and wanted.get("request"), "tries": tries, "started_at": now().isoformat(timespec="seconds"), "finished_at": None}
    write_status(**mine)
    return lambda: write_status(**{**{name: before.get(name) for name in mine}, "state": before.get("state", "current"), "detail": before.get("detail", "")})


class NeedsRights(RuntimeError):
    """Only a person with rights in AWS can do this one."""


# How long the slow steps of an update may take, in minutes. A session of the update role lasts an hour, and AWS says
# nothing about a stack that takes longer. On a trial stack it went on after the hour, forward and back, for 70 minutes.
# With 25, an update that fails at the last moment needs about 62: one for the rest, 25, ten to watch, and 26 to go back.
LONGEST = 25


def needs_time(minutes):
    return f"This update has steps that take about {minutes} minutes, and Harbor can only start shorter ones. Ask an AWS administrator to install it. Nothing was changed."


def as_update_role():
    """CloudFormation, asked with a session of the update role. It is not handed the role, because it would keep it for good."""
    it = boto3.client("sts").assume_role(RoleArn=os.environ["DEPLOY_ROLE"], RoleSessionName=f"{os.environ['NAME']}-update"[:64], DurationSeconds=3600)["Credentials"]
    return boto3.client("cloudformation", aws_access_key_id=it["AccessKeyId"], aws_secret_access_key=it["SecretAccessKey"], aws_session_token=it["SessionToken"])


def change(name, current, parameters, begin=lambda: lambda: None, **template):
    """Changes the stack, unless that would take data away or could not be finished. CloudFormation goes back by itself when Harbor fails after it.

    `begin` is called right before AWS starts, and what it gives back when AWS didn't."""
    if current.get("RoleARN"):
        # CloudFormation would work with that role, whoever asks.
        raise NeedsRights(f"This stack has its own role, {current['RoleARN'].split('/')[-1]}, and AWS uses that role for every change. Harbor doesn't update a stack like this. Ask an AWS administrator to install the update.")
    alarm = next(o["OutputValue"] for o in current["Outputs"] if o["OutputKey"] == "FailingAlarm")
    name = f"{name}-{int(time.time())}"
    as_update_role().create_change_set(
        StackName=os.environ["STACK"], ChangeSetName=name, ChangeSetType="UPDATE", Capabilities=["CAPABILITY_NAMED_IAM"], Parameters=parameters, **template,
        RollbackConfiguration={"RollbackTriggers": [{"Arn": alarm, "Type": "AWS::CloudWatch::Alarm"}], "MonitoringTimeInMinutes": 10},
    )
    for _ in range(60):
        made = stacks.describe_change_set(StackName=os.environ["STACK"], ChangeSetName=name)
        if made["Status"] in ("CREATE_COMPLETE", "FAILED"):
            break
        time.sleep(5)
    if made["Status"] != "CREATE_COMPLETE":
        stacks.delete_change_set(StackName=os.environ["STACK"], ChangeSetName=name)
        raise RuntimeError(f"AWS didn't accept the update: {made.get('StatusReason', 'no reason given')[:400]}")
    changes, more = list(made.get("Changes", [])), made.get("NextToken")
    while more:
        page = stacks.describe_change_set(StackName=os.environ["STACK"], ChangeSetName=name, NextToken=more)
        changes, more = changes + page.get("Changes", []), page.get("NextToken")
    if any(passes_rights(c.get("ResourceChange", {})) for c in changes):
        stacks.delete_change_set(StackName=os.environ["STACK"], ChangeSetName=name)
        raise NeedsRights("This needs more permissions than Harbor has. Ask an AWS administrator to do it once. Nothing was changed.")
    lost = [c["ResourceChange"]["LogicalResourceId"] for c in changes if holds_data(c.get("ResourceChange", {}))]
    if lost:
        stacks.delete_change_set(StackName=os.environ["STACK"], ChangeSetName=name)
        raise RuntimeError(f"This update would replace {', '.join(lost)}, which holds your data, so Harbor didn't install it.")
    # A new session, so that the hour begins here.
    role = as_update_role()
    try:
        never_mind = begin()
    except Exception:
        stacks.delete_change_set(StackName=os.environ["STACK"], ChangeSetName=name)
        raise
    try:
        role.execute_change_set(StackName=os.environ["STACK"], ChangeSetName=name)
    except Exception as error:
        # AWS may have started it and only the answer got lost. If nobody knows, the next look finds out how it ended.
        if not_started(name):
            never_mind()
            raise
        print(json.dumps({"unknown": "start", "why": str(error)}))


def not_started(name):
    try:
        return stacks.describe_change_set(StackName=os.environ["STACK"], ChangeSetName=name)["ExecutionStatus"] in ("AVAILABLE", "UNAVAILABLE", "OBSOLETE")
    except Exception:
        return False


def settings(current):
    return {p["ParameterKey"]: p.get("ParameterValue") for p in current.get("Parameters", [])}


def fix_address(want):
    """Gives the reader an address that never changes, or takes it away again."""
    try:
        if want not in ("on", "off"):
            raise ValueError("The address can only be on or off.")
        current = stack()
        if BUSY in current["StackStatus"]:
            raise RuntimeError("Another change is in progress. Try again in half an hour.")
        has = settings(current)
        if has.get("ReaderAddress") != want:
            change(f"harbor-address-{want}", current, [{"ParameterKey": p, **({"ParameterValue": want} if p == "ReaderAddress" else {"UsePreviousValue": True})} for p in has], UsePreviousTemplate=True)
        detail = ""
    except Exception as error:
        print(json.dumps({"failed": "address", "why": str(error)}))
        detail = str(error)[:500]
    write_status(reader_address={"want": want, "detail": detail, "asked_at": now().isoformat(timespec="seconds")})


def settle_address(status):
    asked = status.get("reader_address")
    if not asked or asked["detail"]:
        return
    current = stack()
    if BUSY not in current["StackStatus"] and settings(current).get("ReaderAddress", "off") != asked["want"]:
        write_status(reader_address={**asked, "detail": "AWS couldn't make this change, so nothing changed. Try again."})


HOLD_DATA = ("AWS::RDS::DBCluster", "AWS::S3::Bucket", "AWS::Cognito::UserPool")
# The keys of the payment providers, which people put in by hand. The update role may delete this one, so a new one can be taken back.
SECRET = "AWS::SecretsManager::Secret"


def passes_rights(change):
    """AWS would refuse it halfway, and then refuse to put things back too. Such a stack takes no update at all."""
    # The update role cannot change itself or its limit. It cannot delete what holds data, and going back deletes what is new.
    return change.get("LogicalResourceId") in ("DeployRole", "Boundary") or (change.get("Action") == "Add" and change.get("ResourceType") in HOLD_DATA)


def holds_data(change):
    """An update may change the database, the files, the staff list and the payment keys. It may never remove or replace them."""
    return change.get("ResourceType") in (*HOLD_DATA, SECRET) and (change.get("Action") == "Remove" or change.get("Replacement") in ("True", "Conditional"))


def trouble(what):
    """The line that rings the alarm for trouble Harbor found, as the program writes it too."""
    counts = [{"Namespace": os.environ["NAME"], "Dimensions": [[]], "Metrics": [{"Name": "alarms", "Unit": "Count"}]}]
    return {"_aws": {"Timestamp": int(time.time() * 1000), "CloudWatchMetrics": counts}, "alarm": what, "what": what, "alarms": 1}


def settle(status):
    """Says how an update that was started has ended."""
    if status.get("state") not in ("updating", "stuck"):
        return status
    it = stack()
    where = it["StackStatus"]
    if status["state"] == "stuck":
        if where == STUCK:
            print(json.dumps(trouble("update_stuck")))
        return status if where == STUCK or BUSY in where else write_status(state="current", detail="", finished_at=now().isoformat(timespec="seconds"))
    if BUSY in where or about_to_start(it, status):
        return status
    if status.get("target") == os.environ["VERSION"] and "ROLLBACK" not in where:
        return write_status(state="current", detail="", finished_at=now().isoformat(timespec="seconds"))
    if where == STUCK:
        print(json.dumps(trouble("update_stuck")))
        return write_status(state="stuck", detail=HALFWAY, failed=status.get("target"))
    return write_status(state="taken_back", detail=f"The update to {status.get('target')} didn't work, so Harbor went back to {os.environ['VERSION']}.", failed=status.get("target"), finished_at=now().isoformat(timespec="seconds"))


def about_to_start(it, status):
    """Whether another run wrote down an update a moment ago that AWS doesn't show yet."""
    try:
        begun = datetime.datetime.fromisoformat(status["started_at"])
    except (KeyError, TypeError, ValueError):
        return False
    changed = it.get("LastUpdatedTime") or it.get("CreationTime")
    return bool(changed) and changed < begun and now() - begun < datetime.timedelta(minutes=5)


def address():
    host = os.environ["HOST"]
    found = {"host": host, "target": os.environ.get("TARGET") or None, "answers": False, "certificate_until": None}
    line = http.client.HTTPSConnection(host, timeout=20, context=ssl.create_default_context())
    try:
        line.connect()
        until = ssl.cert_time_to_seconds(line.sock.getpeercert()["notAfter"])
        found["certificate_until"] = datetime.datetime.fromtimestamp(until, datetime.timezone.utc).isoformat()
        line.request("GET", "/v1/health")
        reply = line.getresponse()
        found["answers"] = reply.status == 200 and "version" in json.loads(reply.read(20_000))
        return found if found["answers"] else {**found, "problem": f"It answered with {reply.status}, and not as Harbor does."}
    except (OSError, ValueError, http.client.HTTPException) as error:
        return {**found, "problem": str(error)[:300]}
    finally:
        line.close()


def alarms():
    pages = boto3.client("sns").get_paginator("list_subscriptions_by_topic").paginate(TopicArn=os.environ["ALERTS"])
    states = [s["SubscriptionArn"] for page in pages for s in page["Subscriptions"]]
    return {"topic": os.environ["ALERTS"].split(":")[-1], "confirmed": sum(s.startswith("arn:") for s in states), "waiting": states.count("PendingConfirmation")}


def backups():
    cluster = boto3.client("rds").describe_db_clusters(DBClusterIdentifier=os.environ["NAME"])["DBClusters"][0]
    first, last = (cluster.get(k) for k in ("EarliestRestorableTime", "LatestRestorableTime"))
    return {"oldest": first and first.isoformat(), "newest": last and last.isoformat(), "days": cluster["BackupRetentionPeriod"]}


# How often Harbor starts the same update by itself.
TRIES = 3


def tried(release, status):
    """How often this update was started since a person last asked for it."""
    tries = status.get("tries")
    return tries["count"] if isinstance(tries, dict) and tries.get("version") == release["version"] and type(tries.get("count")) is int else 0


def given_up(release, status):
    return release["leads"] and status.get("failed") == release["version"] and tried(release, status) >= TRIES and status.get("state") not in ("needs_rights", "stuck", "updating")


def again(release, status):
    """Whether an update that AWS took back is tried once more by itself, once the stack has rested. A newer release may mend what was wrong with one, but the one that brings a new key has no newer one."""
    if not release["leads"] or tried(release, status) >= TRIES or status.get("state") in ("needs_rights", "stuck", "updating"):
        return False
    try:
        return now() - datetime.datetime.fromisoformat(status["finished_at"]) > datetime.timedelta(days=3)
    except (KeyError, TypeError, ValueError):
        return False


def look():
    """Each part on its own, so that one AWS does not answer hides nothing else. What is not known is said as a problem."""
    found, before = {"checked_at": now().isoformat(timespec="seconds")}, read(INSTALL)
    for name, ask, good in (("address", address, "answers"), ("alarms", alarms, "confirmed"), ("backups", backups, "newest")):
        try:
            found[name] = {"problem": None, **ask()}
        except Exception as error:
            print(json.dumps({"failed": name, "why": str(error)}))
            found[name] = {"problem": str(error)[:300]}
        if not found[name].get(good):
            # The guide says more about a step that has waited longer than usual.
            found[name]["since"] = before.get(name, {}).get("since") or found["checked_at"]
    s3.put_object(Bucket=os.environ["FILES"], Key=INSTALL, Body=json.dumps(found).encode(), ContentType="application/json")


# A domain as it can stand in the name of a file, and as SES takes it.
DOMAIN = re.compile(r"(?=.{4,253}\Z)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]([a-z0-9-]{0,61}[a-z0-9])\Z")


def code(error):
    return getattr(error, "response", {}).get("Error", {}).get("Code", "")


def identity(ses, domain):
    """What SES knows of a domain, or nothing when it has never heard of it."""
    try:
        it = ses.get_email_identity(EmailIdentity=domain)
    except Exception as error:
        if code(error) == "NotFoundException":
            return None
        raise
    signs = it.get("DkimAttributes") or {}
    # Somebody who brought a key of their own in SES has no records to add for it. The names there are not ours to explain.
    ours = signs.get("SigningAttributesOrigin", "AWS_SES") != "EXTERNAL"
    where = signs.get("SigningHostedZone") or "dkim.amazonses.com"
    records = [{"name": f"{token}._domainkey.{domain}", "value": f"{token}.{where}"} for token in signs.get("Tokens", [])] if ours else []
    return {"verified": bool(it.get("VerifiedForSendingStatus")), "status": signs.get("Status", "NOT_STARTED"), "records": records}


def sending(ses):
    it = ses.get_account()
    return {"everyone": bool(it.get("ProductionAccessEnabled")), "sending": bool(it.get("SendingEnabled")), "a_day": int((it.get("SendQuota") or {}).get("Max24HourSend", 0)),
            "review": ((it.get("Details") or {}).get("ReviewDetails") or {}).get("Status"), "region": os.environ["AWS_REGION"]}


def zone_of(domain):
    """The name of this install's own zone, when the records of this domain belong in it."""
    if not os.environ.get("ZONE"):
        return None
    zone = boto3.client("route53").get_hosted_zone(Id=os.environ["ZONE"])["HostedZone"]
    name = zone["Name"].rstrip(".").lower()
    return name if not (zone.get("Config") or {}).get("PrivateZone") and (domain == name or domain.endswith(f".{name}")) else None


def add_records(records):
    """Only new ones. A record that is there already stays as it is, whoever made it."""
    dns = boto3.client("route53")
    for record in records:
        change = {"Action": "CREATE", "ResourceRecordSet": {"Name": record["name"], "Type": "CNAME", "TTL": 1800, "ResourceRecords": [{"Value": record["value"]}]}}
        try:
            dns.change_resource_record_sets(HostedZoneId=os.environ["ZONE"], ChangeBatch={"Changes": [change]})
        except Exception as error:
            if code(error) != "InvalidChangeBatch" or "already exists" not in str(error):
                raise


def email(ask):
    """Sets a domain up in SES, or says how far it is. What is written down names no person."""
    domain, act = ask.get("domain"), ask.get("act")
    if not isinstance(domain, str) or not DOMAIN.match(domain) or act not in ("make", "look", "records"):
        raise ValueError("That is not a domain.")
    found = {"asked": ask.get("id"), "checked_at": now().isoformat(timespec="seconds"), "problem": None, "identity": None, "account": None, "zone": None}
    try:
        ses = boto3.client("sesv2")
        found["account"] = sending(ses)
        it = identity(ses, domain)
        if it is None and act == "make":
            try:
                ses.create_email_identity(EmailIdentity=domain, Tags=[{"Key": "harbor:install", "Value": os.environ["NAME"]}])
            except Exception as error:
                if code(error) != "AlreadyExistsException":
                    raise
            it = identity(ses, domain)
        found["identity"] = it
        found["zone"] = zone_of(domain)
        if act == "records":
            if not it or not found["zone"]:
                raise ValueError("The records of this domain are not in the Route 53 zone of this Harbor, so add them where the domain is managed.")
            add_records(it["records"])
    except Exception as error:
        print(json.dumps({"failed": "email", "why": str(error)}))
        found["problem"] = str(error)[:500]
    s3.put_object(Bucket=os.environ["FILES"], Key=f"updates/email/{domain}.json", Body=json.dumps(found).encode(), ContentType="application/json")


def handler(event, _context):
    asked = []
    for message in event.get("Records", []):
        for record in json.loads(message["body"]).get("Records", []):
            body = s3.get_object(Bucket=os.environ["FILES"], Key=record["s3"]["object"]["key"])["Body"].read()
            asked.append({**json.loads(body), "request": message.get("messageId")})
    emails, asked = [a["email"] for a in asked if "email" in a], [a for a in asked if "email" not in a]
    for ask in emails:
        email(ask)
    if emails and not asked:
        # Somebody waits for this answer, and it is no reason to look for a release.
        return
    addresses = [a["reader_address"] for a in asked if "reader_address" in a]
    asked = [a for a in asked if "reader_address" not in a]
    try:
        look()
    except Exception as error:
        # An update somebody asked for goes on without it.
        print(json.dumps({"failed": "look", "why": str(error)}))
    asks_to_look, asked = any(a.get("look") for a in asked), [a for a in asked if not a.get("look")]
    if asks_to_look and not asked and not addresses:
        return
    if not os.environ["DEPLOY_ROLE"]:
        # A pipeline outside this stack does it, and this function may not touch the stack.
        by_others = "The people who run this Harbor for you also update it."
        if addresses:
            write_status(reader_address={"want": addresses[-1], "detail": f"{by_others} Ask them for the address.", "asked_at": now().isoformat(timespec="seconds")})
        if asked:
            write_status(state="current", detail=by_others)
        return
    for want in addresses:
        fix_address(want)
    if addresses and not asked:
        return
    changing = False
    try:
        settle_address(read_status())
        status = settle(read_status())
        # AWS brings a request once more when a run ended without an answer. If its update was started, that was all it asked for.
        asked = [a for a in asked if not a["request"] or a["request"] != status.get("request")]
        seen = seen_before(status)
        remember(seen)
        release = latest(seen)
        remember(release["version"])
        # The downloads take a while, and another run may have started an update since.
        status = read_status()
        waits = status.get("state") == "needs_rights"
        stays = status.get("state") in ("updating", "taken_back", "stuck") or (waits and newer(release) and status.get("failed") == release["version"])
        status = write_status(latest=release, seen=release["version"], state=status["state"] if stays else ("available" if newer(release) else "current"), look_failed=False, **({"detail": ""} if not stays and (waits or status.get("look_failed") or status.get("state") == "busy") else {}))
        if status["state"] == "updating" or not newer(release):
            return
        wanted = next((a for a in asked if a.get("version") == release["version"]), None)
        if wanted:
            changing = True
            apply(release, wanted)
        elif not asked and os.environ["AUTO"] == "on" and given_up(release, status):
            print(json.dumps(trouble("update_stuck")))
            say(detail=f"The update to {release['version']} didn't work {TRIES} times, so Harbor won't start it again by itself. The events of the stack in CloudFormation say why. When that's fixed, press Update.")
        elif not asked and os.environ["AUTO"] == "on" and window_is_open() and (status.get("failed") != release["version"] or again(release, status)):
            changing = True
            apply(release)
        elif asked:
            say(state="available", detail="There is a newer release. Check what is new, then press Update again.")
    except NeedsRights as error:
        # Marked as failed, so that it is not tried again by itself. It stays on the page.
        say(state="needs_rights", failed=release["version"], detail=str(error))
    except StorageTrouble:
        # The run ends here and shows as failed. AWS starts it once more, and an update that began is found in progress then.
        raise
    except Exception as error:
        print(json.dumps({"failed": "update", "why": str(error)}))
        # Seen on the page. Not raised, so a request is never tried twice.
        status = read_status()
        if status.get("state") == "updating":
            return  # started by another run, or begun without an answer. The next look says how it ended
        if asked or changing:
            write_status(state="problem" if asked else status.get("state", "current"), detail=str(error)[:500], look_failed=not changing)
        elif status.get("state", "current") in ("current", "available", "problem") and (status.get("look_failed") or not status.get("detail")):
            # Only until a look goes well, and never in place of what is said about an update.
            write_status(state=status.get("state", "current"), detail=f"Harbor will try again in an hour. The reason: {error}"[:500], look_failed=True)
