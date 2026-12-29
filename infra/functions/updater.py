"""Looks for new Harbor releases every hour, and applies one when an admin asks or the install is set to update itself.

An update is a CloudFormation change set of this same stack, applied with the deploy
role. CloudFormation watches the failing alarm for ten minutes and takes the update
back by itself if it goes off.

It also looks at what only AWS and the internet can say about the install, for the setup
guide in Harbor: whether the address answers, whether alarms reach anybody, and the backups.
"""
import datetime
import hashlib
import http.client
import json
import os
import re
import ssl
import time
import urllib.request
import zoneinfo

import boto3

s3 = boto3.client("s3")
stacks = boto3.client("cloudformation")
STATUS = "updates/status.json"
INSTALL = "updates/install.json"
LATEST = "https://github.com/CoderHelm/harbor/releases/latest/download/latest.json"
FROM = "https://github.com/CoderHelm/harbor/releases/download/"
BUSY = "_IN_PROGRESS"


def number(version):
    found = re.fullmatch(r"v(\d+)\.(\d+)\.(\d+)", version or "")
    return tuple(int(n) for n in found.groups()) if found else None


def fetch(url, limit):
    with urllib.request.urlopen(url, timeout=60) as reply:
        body = reply.read(limit + 1)
    if len(body) > limit:
        raise ValueError("The release file is larger than it should be.")
    return body


def latest():
    """The newest release, or nothing when what is published does not look right."""
    found = json.loads(fetch(LATEST, 20_000))
    if not number(found.get("version")) or not re.fullmatch(r"[0-9a-f]{64}", found.get("sha256", "")):
        raise ValueError("The list of releases could not be read.")
    # Releases that were skipped count too: their steps and their restart come with this one.
    running = number(os.environ["VERSION"]) or (0, 0, 0)
    minutes = sum(m for v, m in (found.get("minutes") or {}).items() if (number(v) or running) > running and type(m) is int)
    restarts = [s for v, s in (found.get("restarts") or {}).items() if (number(v) or running) > running and type(s) is int]
    return {"version": found["version"], "minutes": minutes, "sha256": found["sha256"], "notes": str(found.get("notes", ""))[:4000], "restart_seconds": max(restarts, default=None)}


def read_status():
    try:
        return json.loads(s3.get_object(Bucket=os.environ["FILES"], Key=STATUS)["Body"].read())
    except s3.exceptions.ClientError:
        return {}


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


def newer(release):
    return bool(release) and number(release["version"]) > (number(os.environ["VERSION"]) or (0, 0, 0))


def window_is_open(moment=None):
    local = (moment or now()).astimezone(zoneinfo.ZoneInfo(os.environ["TIMEZONE"]))
    day = os.environ["DAY"]
    return local.hour == int(os.environ["HOUR"]) and day in ("daily", local.strftime("%a").lower())


def apply(release, by):
    current = stack()
    if BUSY in current["StackStatus"]:
        return write_status(state="busy", detail="Another change is in progress. Try again when it is finished.")
    if current["StackStatus"] == STUCK:
        return write_status(state="stuck", detail=HALFWAY)
    if release["minutes"] > LONGEST:
        raise NeedsRights(needs_time(release["minutes"]))
    body = fetch(f"{FROM}{release['version']}/harbor.json", 900_000)
    if hashlib.sha256(body).hexdigest() != release["sha256"]:
        raise ValueError("The downloaded release doesn't match the one that was announced. Nothing was changed.")
    key = f"{release['version']}/harbor.json"
    s3.put_object(Bucket=os.environ["RELEASE"], Key=key, Body=body)
    url = f"https://{os.environ['RELEASE']}.s3.{os.environ['AWS_REGION']}.amazonaws.com/{key}"
    has = {p["ParameterKey"] for p in current.get("Parameters", [])}
    wanted = [p["ParameterKey"] for p in stacks.get_template_summary(TemplateURL=url)["Parameters"]]
    # Settings stay as they are. One that is new in this release takes its default.
    change(f"harbor-{release['version'].replace('.', '-')}", current, [{"ParameterKey": p, "UsePreviousValue": True} for p in wanted if p in has], TemplateURL=url)
    return write_status(state="updating", target=release["version"], by=by, detail="", started_at=now().isoformat(timespec="seconds"), finished_at=None)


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


def change(name, current, parameters, **template):
    """Changes the stack, unless that would take data away or could not be finished. CloudFormation goes back by itself when Harbor fails after it."""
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
    as_update_role().execute_change_set(StackName=os.environ["STACK"], ChangeSetName=name)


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


def passes_rights(change):
    """AWS would refuse it halfway, and then refuse to put things back too. Such a stack takes no update at all."""
    # The update role cannot change itself or its limit. It cannot delete what holds data, and going back deletes what is new.
    return change.get("LogicalResourceId") in ("DeployRole", "Boundary") or (change.get("Action") == "Add" and change.get("ResourceType") in HOLD_DATA)


def holds_data(change):
    """An update may change the database, the files and the staff list. It may never remove or replace them."""
    return change.get("ResourceType") in HOLD_DATA and (change.get("Action") == "Remove" or change.get("Replacement") in ("True", "Conditional"))


def trouble(what):
    """The line that rings the alarm for trouble Harbor found, as the program writes it too."""
    counts = [{"Namespace": os.environ["NAME"], "Dimensions": [[]], "Metrics": [{"Name": "alarms", "Unit": "Count"}]}]
    return {"_aws": {"Timestamp": int(time.time() * 1000), "CloudWatchMetrics": counts}, "alarm": what, "what": what, "alarms": 1}


def settle(status):
    """Says how an update that was started has ended."""
    if status.get("state") not in ("updating", "stuck"):
        return status
    where = stack()["StackStatus"]
    if status["state"] == "stuck":
        if where == STUCK:
            print(json.dumps(trouble("update_stuck")))
        return status if where == STUCK or BUSY in where else write_status(state="current", detail="", finished_at=now().isoformat(timespec="seconds"))
    if BUSY in where:
        return status
    if status.get("target") == os.environ["VERSION"] and "ROLLBACK" not in where:
        return write_status(state="current", detail="", finished_at=now().isoformat(timespec="seconds"))
    if where == STUCK:
        print(json.dumps(trouble("update_stuck")))
        return write_status(state="stuck", detail=HALFWAY, failed=status.get("target"))
    return write_status(state="taken_back", detail=f"The update to {status.get('target')} didn't work, so Harbor went back to {os.environ['VERSION']}.", failed=status.get("target"), finished_at=now().isoformat(timespec="seconds"))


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


def read_install():
    try:
        return json.loads(s3.get_object(Bucket=os.environ["FILES"], Key=INSTALL)["Body"].read())
    except (s3.exceptions.ClientError, ValueError):
        return {}


def look():
    """Each part on its own, so that one AWS does not answer hides nothing else. What is not known is said as a problem."""
    found, before = {"checked_at": now().isoformat(timespec="seconds")}, read_install()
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


def handler(event, _context):
    asked = []
    for message in event.get("Records", []):
        for record in json.loads(message["body"]).get("Records", []):
            body = s3.get_object(Bucket=os.environ["FILES"], Key=record["s3"]["object"]["key"])["Body"].read()
            asked.append(json.loads(body))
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
        release = latest()
        waits = status.get("state") == "needs_rights"
        stays = status.get("state") in ("updating", "taken_back", "stuck") or (waits and newer(release) and status.get("failed") == release["version"])
        status = write_status(latest=release, state=status["state"] if stays else ("available" if newer(release) else "current"), look_failed=False, **({"detail": ""} if not stays and (waits or status.get("look_failed")) else {}))
        if status["state"] == "updating" or not newer(release):
            return
        wanted = next((a for a in asked if a.get("version") == release["version"]), None)
        if wanted:
            changing = True
            apply(release, str(wanted.get("by", "An admin"))[:200])
        elif not asked and os.environ["AUTO"] == "on" and window_is_open() and status.get("failed") != release["version"]:
            changing = True
            apply(release, "Automatic")
        elif asked:
            write_status(state="available", detail="There is a newer release. Check what is new, then press Update again.")
    except NeedsRights as error:
        # Marked as failed, so that it is not tried again by itself. It stays on the page.
        write_status(state="needs_rights", failed=release["version"], detail=str(error))
    except Exception as error:
        print(json.dumps({"failed": "update", "why": str(error)}))
        # Seen on the page. Not raised, so a request is never tried twice.
        status = read_status()
        if asked or changing:
            write_status(state="problem" if asked else status.get("state", "current"), detail=str(error)[:500], look_failed=not changing)
        elif status.get("state", "current") in ("current", "available", "problem") and (status.get("look_failed") or not status.get("detail")):
            # Only until a look goes well, and never in place of what is said about an update.
            write_status(state=status.get("state", "current"), detail=f"Harbor will try again in an hour. The reason: {error}"[:500], look_failed=True)
