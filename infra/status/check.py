"""Looks at a Harbor from outside, once a minute, and writes down what it saw. infra/status/README.md.

It knows nothing of members or teams, and the page says only which part works. A minute nobody looked is
never counted as a good one: the page has the number of looks beside the number that failed.
"""
import datetime
import json
import os
import time
import urllib.error
import urllib.request

import boto3
from botocore.config import Config
from botocore.exceptions import ClientError

QUICK = Config(connect_timeout=3, read_timeout=5, retries={"total_max_attempts": 2})
E = os.environ
KEEP_DAYS = 90
STATE = "state.json"
PATIENCE = 8


def fetch(path, host=None, key=None):
    """The answer of Harbor, or the reason there was none."""
    headers = {"User-Agent": "harbor-status", **({"X-Api-Key": key} if key else {})}
    request = urllib.request.Request(f"https://{host or E['WATCH']}{path}", headers=headers)
    with urllib.request.urlopen(request, timeout=PATIENCE) as answer:
        return answer.status, answer.read(2_000_000)


def says(path, right, **more):
    def look():
        status, body = fetch(path, **more)
        return status == 200 and bool(right(body))
    return look


def works(function, alarms):
    """AWS itself says whether a function is there, and whether one of its alarms rings. Nothing is started."""
    def look():
        name = f"{E['INSTALL']}-{function}"
        at = boto3.client("lambda", region_name=E["REGION"], config=QUICK).get_function_configuration(FunctionName=name)
        if at["State"] == "Failed" or at.get("LastUpdateStatus") == "Failed":
            return False
        ringing = boto3.client("cloudwatch", region_name=E["REGION"], config=QUICK).describe_alarms(
            AlarmNames=[f"{E['INSTALL']}-{a}" for a in alarms], StateValue="ALARM")
        return not ringing["MetricAlarms"]
    return look


def mail():
    account = boto3.client("sesv2", region_name=E["REGION"], config=QUICK).get_account()
    return account["SendingEnabled"] and account.get("EnforcementStatus") != "SHUTDOWN" and works("mailer", ["mailer-failing", "mail-stuck", "mail-late"])()


def parts():
    """What is looked at. A part that is not set up is not on the page."""
    yield "sign-in", "Sign-in page", says("/", lambda b: b"<html" in b.lower())
    yield "api", "API", says("/v1/health", lambda b: json.loads(b)["version"])
    yield "database", "Database", says("/v1/ready", lambda b: json.loads(b)["ok"] is True)
    if E.get("CLUB") and E.get("KEY"):
        def schedule():
            key = boto3.client("ssm", config=QUICK).get_parameter(Name=E["KEY"], WithDecryption=True)["Parameter"]["Value"]
            today = now().date().isoformat()
            path = f"/v1/schedule?club_id={E['CLUB']}&from={today}&to={today}"
            return says(path, lambda b: "sessions" in json.loads(b), host=E.get("CLUB_HOST"), key=key)()
        yield "booking", "Schedule and booking", schedule
    if E.get("INSTALL"):
        yield "payments", "Payments", works("payments", ["payments-failing", "payments-stuck", "payments-late"])
        if E.get("MAILS") == "yes":
            yield "email", "Email", mail


def now():
    return datetime.datetime.now(datetime.timezone.utc)


def seen(name, look):
    """True or False. One lost packet is no outage, so a part has a second chance."""
    for turn in (1, 2):
        try:
            if look():
                return True
            why = "it answered, but not as it should"
        except Exception as e:  # noqa: BLE001 every reason means that it did not work
            why = f"{type(e).__name__}: {e}"[:300]
        print(json.dumps({"part": name, "turn": turn, "why": why}))
        if turn == 1:
            time.sleep(2)
    return False


def add(state, at, looked):
    """The state after one more look. `looked` has the id, the name and True or False of each part."""
    day, moment = at.date().isoformat(), at.strftime("%Y-%m-%dT%H:%M:%SZ")
    first = (at.date() - datetime.timedelta(days=KEEP_DAYS - 1)).isoformat()
    before = {p["id"]: p for p in state.get("parts", [])}
    after = []
    for part, name, ok in looked:
        old = before.get(part, {})
        days = {d: n for d, n in old.get("days", {}).items() if d >= first}
        asked, failed = days.get(day, [0, 0])
        days[day] = [asked + 1, failed + (not ok)]
        since = old["since"] if old.get("ok") == ok else moment
        after.append({"id": part, "name": name, "ok": ok, "since": since, "days": days})
    return {"at": moment, "parts": after}


def handler(event, context):
    s3 = boto3.client("s3", config=QUICK)
    try:
        state = json.loads(s3.get_object(Bucket=E["BUCKET"], Key=STATE)["Body"].read())
    except ClientError as e:
        # Only a page that is new has no history. Any other reason must not wipe out what there is.
        if e.response["Error"]["Code"] != "NoSuchKey":
            raise
        state = {}
    looked = [(part, name, seen(part, look)) for part, name, look in parts()]
    body = json.dumps(add(state, now(), looked), separators=(",", ":"))
    s3.put_object(Bucket=E["BUCKET"], Key=STATE, Body=body, ContentType="application/json", CacheControl="max-age=20")
