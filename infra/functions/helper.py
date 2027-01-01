"""Does what CloudFormation cannot do by itself while a Harbor stack is made, updated or deleted."""
import concurrent.futures
import hashlib
import http.client
import itertools
import json
import os
import re
import time
import urllib.request

import boto3
from botocore.config import Config

s3 = boto3.client("s3")
data = boto3.client("rds-data")
functions = boto3.client("lambda", config=Config(read_timeout=895, retries={"max_attempts": 0}))


def fetch(url, limit=150_000_000, seconds=240):
    """The whole file, or an error once `seconds` are over. In parts, because the timeout only counts from one byte to the next."""
    until, parts, size = time.monotonic() + seconds, [], 0
    with urllib.request.urlopen(url, timeout=30) as reply:
        while part := reply.read1(1 << 20):
            size += len(part)
            if size > limit:
                raise ValueError("The file is larger than it should be. Nothing was installed.")
            if time.monotonic() > until:
                raise TimeoutError("GitHub took too long to answer. Nothing was installed.")
            parts.append(part)
        # A connection that breaks looks like the end of the file. What was promised and didn't come is counted here.
        if getattr(reply, "length", None):
            raise ConnectionError("The connection broke before the whole file was there.")
    return b"".join(parts)


def is_there(key, expected):
    """A file in the release bucket is taken only when it is exactly the right one, whoever put it there."""
    try:
        return hashlib.sha256(s3.get_object(Bucket=os.environ["RELEASE"], Key=key)["Body"].read()).hexdigest() == expected
    except s3.exceptions.ClientError:
        return False


def release(props):
    """Fetches the release's files and refuses any that is not exactly the one this template names."""
    # An account that cannot reach the release has this long to put the file there by hand. CloudFormation waits 890 seconds.
    end, told = time.monotonic() + 600, False
    for file in props["Files"]:
        name, expected = file["name"], file["sha256"]
        if not re.fullmatch(r"[a-z0-9.-]+", name) or not re.fullmatch(r"[0-9a-f]{64}", expected):
            raise ValueError("The template names a file it should not.")
        key = f"{props['Version']}/{name}"
        # An update from Harbor puts it there first, and so may a person where GitHub can't be reached.
        while not is_there(key, expected):
            try:
                # What is still on its way when the ten minutes are over has four more.
                body = fetch(f"{props['Source']}/{name}", seconds=min(240, end + 240 - time.monotonic()))
            except (OSError, http.client.HTTPException) as error:
                if not told:
                    print(json.dumps({"waits": f"{name} could not be downloaded: {error}. Put it in the bucket {os.environ['RELEASE']} as {key} within ten minutes."}))
                    told = True
                if time.monotonic() > end:
                    raise RuntimeError(f"{name} could not be downloaded: {error}. It was not put in the release bucket by hand either.") from error
                time.sleep(10)
                continue
            if hashlib.sha256(body).hexdigest() != expected:
                raise ValueError(f"{name} is not the file this release was made with. Nothing was installed.")
            s3.put_object(Bucket=os.environ["RELEASE"], Key=key, Body=body)


USERS = """
DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'harbor_owner') THEN CREATE ROLE harbor_owner LOGIN; END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'harbor_app') THEN CREATE ROLE harbor_app LOGIN; END IF;
END $$
"""


def may_make(props):
    """Who may make databases. The public demo and a server with many teams, which also end the sessions of those they throw away."""
    if props.get("Hosting") == "many":
        return [
            # A user for each team, made by the owner and signing in with AWS as well.
            "ALTER ROLE harbor_owner CREATEDB CREATEROLE",
            "GRANT harbor_app TO harbor_owner",
            "GRANT rds_iam TO harbor_owner WITH ADMIN OPTION",
            # The list of teams is for the program's own two users. A team's user cannot even connect to it.
            "REVOKE ALL ON DATABASE harbor FROM PUBLIC",
            "GRANT CONNECT ON DATABASE harbor TO harbor_app",
        ]
    if props.get("Demo") == "on":
        return ["ALTER ROLE harbor_owner CREATEDB", "GRANT harbor_app TO harbor_owner"]
    return ["ALTER ROLE harbor_owner NOCREATEDB", "REVOKE harbor_app FROM harbor_owner"]


def ask(props, sql, tries=40):
    for attempt in range(tries):
        try:
            return data.execute_statement(resourceArn=props["Cluster"], secretArn=props["Secret"], database="harbor", sql=sql)
        except Exception as error:  # a new or sleeping database takes a while to answer
            if attempt == tries - 1 or code(error) not in ("DatabaseResumingException", "DatabaseUnavailableException", "ServiceUnavailableError", "DatabaseNotFoundException", "HttpEndpointNotEnabledException"):
                raise
            time.sleep(10)


def code(error):
    return getattr(error, "response", {}).get("Error", {}).get("Code", "")


def database_users(props):
    """Makes the two database users. Both sign in with AWS roles and have no password."""
    for sql in (
        USERS,
        "GRANT rds_iam TO harbor_owner, harbor_app",
        "GRANT ALL ON DATABASE harbor TO harbor_owner",
        "GRANT CREATE ON SCHEMA public TO harbor_owner",
        *may_make(props),
    ):
        ask(props, sql)


def migrate(_props):
    """Applies the database changes. Says whether there are teams left for another run."""
    for attempt in range(6):
        reply = functions.invoke(FunctionName=f"{os.environ['NAME']}-migrate", Payload=b"{}")
        answer = json.loads(reply["Payload"].read() or b"{}")
        if not reply.get("FunctionError"):
            return bool((answer or {}).get("more"))
        why = str(answer.get("errorMessage", "unknown"))
        # A database that is just waking or a role that is just made is worth another try.
        if attempt == 5 or not re.search(r"could not (connect|list|read|store|remove)|timed out|PAM|pool|doing a lot", why):
            raise RuntimeError(f"The database changes did not apply: {why[:600]}")
        time.sleep(15)


def delete_page(bucket, page):
    keys = [{"Key": item["Key"]} for item in page.get("Contents", [])]
    kept = s3.delete_objects(Bucket=bucket, Delete={"Objects": keys, "Quiet": True}).get("Errors", []) if keys else []
    if kept:
        raise RuntimeError(f"S3 kept {len(kept)} files in {bucket}, such as {kept[0]['Key']}: {kept[0].get('Code')}")


def empty(bucket):
    """Deletes everything in a bucket, a thousand at a time and eight times at once."""
    # CloudFormation waits 890 seconds for an answer, so this ends before.
    end = time.monotonic() + 780
    pages = iter(s3.get_paginator("list_objects_v2").paginate(Bucket=bucket))
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        while some := list(itertools.islice(pages, 8)):
            list(pool.map(lambda page: delete_page(bucket, page), some))
            if time.monotonic() > end:
                raise RuntimeError(f"There was not enough time for all of {bucket}, so not all of it is deleted. Empty and delete it by hand.")


def forget_secrets(path):
    """Takes the secrets Harbor kept away with the install."""
    ssm = boto3.client("ssm")
    for page in ssm.get_paginator("get_parameters_by_path").paginate(Path=path, Recursive=True, WithDecryption=False):
        names = [item["Name"] for item in page["Parameters"]]
        if names:
            ssm.delete_parameters(Names=names)


def log_days(props, deleting):
    """How long a log is kept that AWS makes by itself. It may be there already, and it goes with the install."""
    logs, name = boto3.client("logs"), props["Log"]
    for attempt in range(6):
        try:
            if deleting:
                logs.delete_log_group(logGroupName=name)
                return
            try:
                logs.create_log_group(logGroupName=name)
            except Exception as error:
                if code(error) != "ResourceAlreadyExistsException":
                    raise
            logs.put_retention_policy(logGroupName=name, retentionInDays=int(props["Days"]))
            return
        except Exception as error:
            if deleting and code(error) == "ResourceNotFoundException":
                return
            # A right that was just given takes a moment to hold.
            if attempt == 5 or code(error) not in ("AccessDeniedException", "OperationAbortedException"):
                raise
            time.sleep(10)


def protect(deleting):
    """The database cannot be deleted by itself. This is set last and taken away first, so that a first install that
    fails, and an install that is deleted, need nothing done by hand."""
    rds, name = boto3.client("rds"), os.environ["NAME"]
    for attempt in range(12):
        try:
            rds.modify_db_cluster(DBClusterIdentifier=name, DeletionProtection=not deleting, ApplyImmediately=True)
            return
        except Exception as error:
            if deleting and code(error) == "DBClusterNotFoundFault":
                return
            # The database may be busy with something else, and a right that was just given takes a moment to hold.
            if attempt == 11 or code(error) not in ("AccessDenied", "AccessDeniedException", "InvalidDBClusterStateFault"):
                raise
            time.sleep(10)


# What passes by itself: a right that was just given, a change by somebody else, AWS busy, and a list that is not everywhere yet.
PASSES = ("AccessDeniedException", "WAFOptimisticLockException", "WAFInternalErrorException", "WAFTagOperationException", "WAFTagOperationInternalErrorException", "WAFUnavailableEntityException", "WAFDuplicateItemException")


def wall(props, deleting):
    """The firewall of an install outside us-east-1. AWS keeps those for CloudFront only there, where the stack cannot make
    one. It is found again by its name, so a step that runs twice makes no second one, and it is changed in place, so the
    address in front of Harbor is never without it."""
    waf, name, ours = boto3.client("wafv2", region_name="us-east-1"), os.environ["NAME"], {"Scope": "CLOUDFRONT"}

    def found():
        more = {}
        while True:
            page = waf.list_web_acls(**ours, Limit=100, **more)
            for one in page.get("WebACLs", []):
                if one["Name"] == name:
                    return one
            if not page.get("NextMarker") or not page.get("WebACLs"):
                return None
            more = {"NextMarker": page["NextMarker"]}

    made = False
    for attempt in range(24):
        try:
            one = found()
            if deleting:
                if one:
                    waf.delete_web_acl(**ours, Name=name, Id=one["Id"], LockToken=one["LockToken"])
                return None
            if one:
                if not made:
                    waf.update_web_acl(**ours, Name=name, Id=one["Id"], LockToken=one["LockToken"], **json.loads(props["Wall"]))
                return {"Arn": one["ARN"]}
            if not made:
                waf.create_web_acl(**ours, Name=name, Tags=props["Tags"], **json.loads(props["Wall"]))
                made = True
        except Exception as error:
            if deleting and code(error) == "WAFNonexistentItemException":
                return None
            # It is let go some time after the address in front of Harbor is.
            if attempt == 23 or code(error) not in PASSES + (("WAFAssociatedItemException",) if deleting else ()):
                if deleting:
                    raise ValueError(f"The firewall {name} in us-east-1 stayed. Delete it by hand in the AWS WAF console, under Global (CloudFront). AWS said: {error}") from error
                raise
        time.sleep(10)
    raise ValueError(f"AWS made the firewall {name} in us-east-1 and does not show it yet. Try again in some minutes.")


# What AWS leaves free in an account whatever is asked for.
LEFT_FREE = 100
# More has no use: at a tenth of a second for each, it is more than the gateway lets through.
ENOUGH = 100
# Fewer would hold up a club on a busy evening, so then there is no limit.
TOO_FEW = 20
# What a server with many teams needs, as the template sets it.
MANY = 60


def allowed(props):
    """About how many connections AWS allows at this DatabaseMax: 189 at 1, 823 at 4, 1,669 at 8 and 3,360 at 16.
    https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/aurora-serverless-v2.setting-capacity.html#aurora-serverless-v2.max-connections"""
    return min(2000 if float(props["Min"]) < 1 else 5000, 189 + (int(props["Max"]) - 1) * 211)


def fits(connections):
    """20 stay free for AWS and for whoever looks after the database, and 45 for nine workers with 5 each.
    A request holds up to 2, and during an update the functions from before are there as well."""
    return min(ENOUGH, (connections - 20 - 45) // 4)


def kept():
    """What the web function has kept for itself, or nothing when it is not made yet."""
    try:
        return functions.get_function_concurrency(FunctionName=f"{os.environ['NAME']}-api").get("ReservedConcurrentExecutions", 0)
    except Exception as error:
        if code(error) == "ResourceNotFoundException":
            return None
        raise


def spare(own):
    return functions.get_account_settings()["AccountLimit"]["UnreservedConcurrentExecutions"] + own - LEFT_FREE


def limit(props, connections):
    """Sets how many requests are answered at once, and says so. Never more than the account has to spare."""
    api, wanted = f"{os.environ['NAME']}-api", props["Wanted"]
    own = kept() or 0
    free = spare(own)
    most = int(wanted) if wanted != "auto" else 24 if props["Demo"] == "on" else fits(connections)
    if wanted == "0":
        said = "No limit on requests at once, as RequestsAtOnce says."
    elif free < min(most, TOO_FEW):
        most, said = 0, "No limit on requests at once, because this account has too few of Lambda's concurrent executions to spare."
    elif free < most:
        most, said = free, f"At most {free} requests at once. {most} would fit the database, but this account has no more of Lambda's concurrent executions to spare."
    else:
        said = f"At most {most} requests at once."
    if most and most != own:
        functions.put_function_concurrency(FunctionName=api, ReservedConcurrentExecutions=most)
    elif own and not most:
        functions.delete_function_concurrency(FunctionName=api)
    return said


def room(props):
    """Fits Harbor into its database and its account. An install or an update never fails for it."""
    expected, now, says = allowed(props), None, []
    if props["Demo"] != "on":  # a demo may sleep, and is not woken for this
        try:
            now = int(ask(props, "SHOW max_connections", 12)["records"][0][0]["stringValue"])
        except Exception as error:
            print(json.dumps({"unknown": "connections", "why": str(error)}))
    if props["Hosting"] != "many":
        try:
            says.append(limit(props, now or expected))
        except Exception as error:
            print(json.dumps({"unknown": "room", "why": str(error)}))
            says.append("The limit on requests at once could not be set. The log of the function helper says why.")
    if now:
        says.append(f"The database allows {now} connections.")
        # A database reads this from its size when it starts, and a new DatabaseMax does not start it again.
        if abs(expected - now) > 0.2 * max(expected, now):
            says.append(f"DatabaseMax allows about {expected}, but only after a restart of the database. Reboot {os.environ['NAME']}-1 in the RDS console when the club is closed.")
    return {"Says": " ".join(says)}


def enough():
    """Before a server with many teams gets its database: whether this account has room for its requests."""
    try:
        if kept() is not None:
            return  # it runs already
        free = spare(0)
    except Exception as error:
        print(json.dumps({"unknown": "room", "why": str(error)}))
        return
    if free < MANY:
        raise ValueError(f"This account has {max(free, 0)} of Lambda's concurrent executions to spare in this region, and a server with many teams needs {MANY}. Ask AWS for more under Service Quotas, Lambda, Concurrent executions. The database was not made.")


# What names or fills the database and the files. AWS would make new, empty ones for another value.
MADE_WITH = ("Stage", "AccountInNames", "Hosting", "RestoreFromSnapshot")




def going_back(event):
    """Whether AWS is taking an update back. It then asks for the values from before, which have to pass."""
    try:
        return boto3.client("cloudformation").describe_stacks(StackName=event["StackId"])["Stacks"][0]["StackStatus"].startswith("UPDATE_ROLLBACK")
    except Exception as error:
        print(json.dumps({"unknown": "stack", "why": str(error)}))
        return False


def stays(event):
    """Refuses an update that would replace the data. Everything else in the stack waits for this."""
    old, new = event["OldResourceProperties"], event["ResourceProperties"]
    changed = [name for name in MADE_WITH if name in old and old[name] != new.get(name)]
    if changed and not going_back(event):
        raise ValueError(" ".join(f"{name} is chosen when Harbor is installed and stays {old[name] or 'empty'}." for name in changed) + " Nothing was replaced, and Harbor goes on with the settings it had.")


def act(event):
    """Answers with True when it has to be called once more for the same thing, or with what the stack may read."""
    props, kind, deleting = event["ResourceProperties"], event["ResourceProperties"]["Kind"], event["RequestType"] == "Delete"
    if kind == "release":
        if deleting:
            empty(os.environ["RELEASE"])
        else:
            release(props)
    elif kind == "database-users" and not deleting:
        database_users(props)
    elif kind == "migrate" and not deleting:
        return migrate(props)
    elif kind == "room":
        # What was set goes with the function.
        return {"Says": ""} if deleting else room(props)
    elif kind == "enough" and event["RequestType"] == "Update":
        stays(event)
    elif kind == "enough" and not deleting and props["Hosting"] == "many":
        enough()
    elif kind == "log-days":
        log_days(props, deleting)
    elif kind == "protected":
        protect(deleting)
    elif kind == "wall":
        return wall(props, deleting)
    elif kind == "secrets" and deleting:
        forget_secrets(props["Path"])
    elif kind == "files" and deleting and props.get("Keep") == "false":
        # CloudFormation leaves the bucket alone, so it goes here, once its owner has said so.
        empty(os.environ["FILES"])
        s3.delete_bucket(Bucket=os.environ["FILES"])


def handler(event, context):
    if "RequestType" not in event:  # the clock, since an account may be given more
        print(json.dumps(room(event)))
        return
    status, reason, answer = "SUCCESS", "", None
    try:
        answer = act(event)
        if answer is True:
            # AWS stops a function after 15 minutes, so a server with many teams takes several.
            functions.invoke(FunctionName=context.function_name, InvocationType="Event", Payload=json.dumps(event).encode())
            return
    except Exception as error:
        print(json.dumps({"failed": event["ResourceProperties"].get("Kind"), "why": str(error)}))
        # A stack must always be deletable, so a failure while deleting is only written down.
        reason = str(error)[:900]
        if event["RequestType"] != "Delete":
            status = "FAILED"
    body = json.dumps({
        "Status": status, "Reason": reason or f"See the log {context.log_group_name}", "StackId": event["StackId"], "RequestId": event["RequestId"],
        "LogicalResourceId": event["LogicalResourceId"], "PhysicalResourceId": event.get("PhysicalResourceId") or f"harbor-{event['LogicalResourceId']}",
        "Data": answer or {},
    }).encode()
    request = urllib.request.Request(event["ResponseURL"], data=body, method="PUT", headers={"content-type": ""})
    urllib.request.urlopen(request, timeout=30).close()
