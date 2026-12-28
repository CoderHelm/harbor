"""The helper and the updater, with AWS replaced by small fakes."""
import datetime
import hashlib
import importlib.util
import io
import json
import tempfile
import subprocess
import os
import pathlib
import ssl
import sys
import types
import unittest
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent.parent / "functions"


class Missing(Exception):
    pass


class Bucket:
    exceptions = types.SimpleNamespace(ClientError=Missing)

    def __init__(self):
        self.files = {}

    def get_object(self, Bucket, Key):
        if (Bucket, Key) not in self.files:
            raise Missing(Key)
        return {"Body": io.BytesIO(self.files[(Bucket, Key)])}

    def put_object(self, Bucket, Key, Body, **_):
        self.files[(Bucket, Key)] = Body


def load(name, **environment):
    made = {}
    boto3 = types.ModuleType("boto3")
    boto3.client = lambda service, **_: made.setdefault(service, Bucket() if service == "s3" else mock.MagicMock())
    config = types.ModuleType("botocore.config")
    config.Config = lambda **_: None
    with mock.patch.dict(sys.modules, {"boto3": boto3, "botocore": types.ModuleType("botocore"), "botocore.config": config}):
        spec = importlib.util.spec_from_file_location(name, HERE / f"{name}.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    os.environ.update(environment)
    return module, made


def reply(body):
    return mock.MagicMock(__enter__=lambda s: types.SimpleNamespace(read=lambda *_: body), __exit__=lambda *_: False)


class Helper(unittest.TestCase):
    def setUp(self):
        self.it, self.aws = load("helper", NAME="harbor-test", RELEASE="release", FILES="files")
        self.good = b"the program"
        self.props = {"Kind": "release", "Version": "v1.0.0", "Source": "https://example.com/v1.0.0", "Files": [{"name": "harbor.zip", "sha256": hashlib.sha256(self.good).hexdigest()}]}

    def test_secrets_go_with_the_install_and_not_before(self):
        pages = [{"Parameters": [{"Name": "/harbor-test/directory/key"}, {"Name": "/harbor-test/directory/1"}]}, {"Parameters": []}]
        ssm = mock.MagicMock()
        ssm.get_paginator.return_value.paginate.return_value = pages
        self.it.boto3.client = lambda service, **_: ssm
        event = {"RequestType": "Update", "ResourceProperties": {"Kind": "secrets", "Path": "/harbor-test/directory"}}
        self.it.act(event)
        ssm.delete_parameters.assert_not_called()
        self.it.act({**event, "RequestType": "Delete"})
        ssm.delete_parameters.assert_called_once_with(Names=["/harbor-test/directory/key", "/harbor-test/directory/1"])

    def fitted(self, connections=1669, free=1000, own=0, refuse=None, **more):
        """What was set, and what the stack is told."""
        lambdas = self.it.functions = mock.MagicMock()
        lambdas.get_account_settings.return_value = {"AccountLimit": {"UnreservedConcurrentExecutions": free}}
        lambdas.get_function_concurrency.return_value = {"ReservedConcurrentExecutions": own} if own else {}
        if refuse:
            getattr(lambdas, refuse).side_effect = RuntimeError("AccessDeniedException")
        self.it.data = mock.MagicMock()
        self.it.data.execute_statement.return_value = {"records": [[{"stringValue": str(connections)}]]}
        props = {"Kind": "room", "Wanted": "auto", "Hosting": "one", "Demo": "off", "Min": "0.5", "Max": "8", "Cluster": "c", "Secret": "s", **more}
        says = self.it.act({"RequestType": "Update", "ResourceProperties": props})["Says"]
        put = [c.kwargs["ReservedConcurrentExecutions"] for c in lambdas.put_function_concurrency.call_args_list]
        return (put[0] if put else "taken away" if lambdas.delete_function_concurrency.called else None), says

    def test_requests_fit_the_database_and_the_account(self):
        for given, wanted in [
            ({}, 100),
            ({"connections": 189, "Max": "1"}, 31),
            # The database still has the size it started with.
            ({"connections": 189, "Max": "8"}, 31),
            ({"free": 170}, 70),
            ({"free": 170, "own": 100}, None),
            ({"free": 100, "own": 40}, None),
            # The account was given more.
            ({"free": 900, "own": 40}, 100),
            ({"free": 10}, None),
            ({"free": 90, "own": 20}, "taken away"),
            ({"Wanted": "300"}, 300),
            ({"Wanted": "300", "free": 250}, 150),
            ({"Wanted": "5"}, 5),
            ({"Wanted": "0", "own": 100}, "taken away"),
            ({"Demo": "on", "Max": "2"}, 24),
            ({"Hosting": "many"}, None),
        ]:
            with self.subTest(given):
                self.assertEqual(self.fitted(**given)[0], wanted)

    def test_an_install_goes_on_when_the_limit_cannot_be_set(self):
        for call in ("get_account_settings", "get_function_concurrency", "put_function_concurrency"):
            self.assertIn("could not be set", self.fitted(refuse=call)[1])

    def test_a_new_size_that_waits_for_a_restart_is_said(self):
        self.assertIn("only after a restart", self.fitted(connections=189, Max="8")[1])
        for size, connections in [("1", 189), ("4", 823), ("8", 1669), ("16", 2000)]:
            self.assertNotIn("restart", self.fitted(connections=connections, Max=size)[1])
        self.assertNotIn("restart", self.fitted(connections=3360, Max="16", Min="1")[1])
        # A demo that sleeps is not woken for it.
        self.fitted(Demo="on")
        self.it.data.execute_statement.assert_not_called()

    def test_the_clock_looks_again_without_a_stack(self):
        self.fitted()
        with mock.patch.object(self.it.urllib.request, "urlopen") as answered:
            self.it.handler({"Wanted": "auto", "Hosting": "one", "Demo": "off", "Min": "0.5", "Max": "8", "Cluster": "c", "Secret": "s"}, None)
        self.assertEqual(self.it.functions.put_function_concurrency.call_count, 2)
        answered.assert_not_called()

    def test_the_log_of_the_database_is_kept_for_as_long_as_the_others(self):
        def refused(why):
            error = Exception(why)
            error.response = {"Error": {"Code": why}}
            return error
        logs = self.it.boto3.client("logs")
        event = {"RequestType": "Create", "ResourceProperties": {"Kind": "log-days", "Log": "/aws/rds/cluster/harbor-test/postgresql", "Days": "90"}}
        # It is there already, and the right to change it holds only at the second try.
        logs.create_log_group.side_effect = refused("ResourceAlreadyExistsException")
        logs.put_retention_policy.side_effect = [refused("AccessDeniedException"), None]
        with mock.patch.object(self.it.time, "sleep") as slept:
            self.it.act(event)
        logs.put_retention_policy.assert_called_with(logGroupName="/aws/rds/cluster/harbor-test/postgresql", retentionInDays=90)
        self.assertEqual(slept.call_count, 1)
        logs.delete_log_group.assert_not_called()
        logs.create_log_group.side_effect = refused("LimitExceededException")
        with self.assertRaises(Exception):
            self.it.act(event)
        logs.delete_log_group.side_effect = refused("ResourceNotFoundException")
        self.it.act({**event, "RequestType": "Delete"})
        logs.delete_log_group.assert_called_once()

    def test_the_database_is_protected_last_and_let_go_first(self):
        def refused(why):
            error = Exception(why)
            error.response = {"Error": {"Code": why}}
            return error
        rds, event = self.it.boto3.client("rds"), {"RequestType": "Create", "ResourceProperties": {"Kind": "protected"}}
        rds.modify_db_cluster.side_effect = [refused("InvalidDBClusterStateFault"), refused("AccessDenied"), None]
        with mock.patch.object(self.it.time, "sleep") as slept:
            self.it.act(event)
        self.assertEqual(slept.call_count, 2)
        rds.modify_db_cluster.assert_called_with(DBClusterIdentifier=self.it.os.environ["NAME"], DeletionProtection=True, ApplyImmediately=True)
        # A failure is not hidden: an install that says it is protected is.
        rds.modify_db_cluster.side_effect = refused("InvalidParameterValue")
        with self.assertRaises(Exception):
            self.it.act(event)
        rds.modify_db_cluster.side_effect = refused("DBClusterNotFoundFault")
        self.it.act({**event, "RequestType": "Delete"})
        self.assertIs(rds.modify_db_cluster.call_args.kwargs["DeletionProtection"], False)

    def test_a_server_with_many_teams_is_not_begun_without_room(self):
        class Gone(Exception):
            response = {"Error": {"Code": "ResourceNotFoundException"}}

        def begin(free, there=False, kind="Create", hosting="many"):
            self.fitted(free=free, own=60 if there else 0)
            if not there:
                self.it.functions.get_function_concurrency.side_effect = Gone()
            same = {"Kind": "enough", "Hosting": hosting}
            self.it.act({"RequestType": kind, "ResourceProperties": same, "OldResourceProperties": same})

        with self.assertRaisesRegex(ValueError, "needs 60"):
            begin(150)
        begin(160)
        begin(10, there=True)
        begin(10, kind="Update")
        begin(10, hosting="one")

    def test_what_an_install_is_made_with_stays(self):
        made = {"Kind": "enough", "Stage": "prod", "AccountInNames": "off", "Hosting": "one", "RestoreFromSnapshot": ""}
        cloud = mock.MagicMock()
        self.it.boto3.client = lambda service, **_: cloud

        def update(old, new, status="UPDATE_IN_PROGRESS"):
            cloud.describe_stacks.return_value = {"Stacks": [{"StackStatus": status}]}
            self.it.act({"RequestType": "Update", "StackId": "arn:stack", "ResourceProperties": new, "OldResourceProperties": old})

        for name, value, said in (("Stage", "club", "stays prod"), ("AccountInNames", "on", "stays off"), ("Hosting", "many", "stays one"), ("RestoreFromSnapshot", "a-snapshot", "stays empty")):
            changed = {**made, name: value}
            with self.assertRaisesRegex(ValueError, f"^{name} is chosen when Harbor is installed and {said}. Nothing was replaced"):
                update(made, changed)
            # AWS then calls again with the two swapped.
            update(changed, made, "UPDATE_ROLLBACK_IN_PROGRESS")
        cloud.describe_stacks.assert_called_with(StackName="arn:stack")
        with self.assertRaisesRegex(ValueError, "^RestoreFromSnapshot .* stays a-snapshot"):
            update({**made, "RestoreFromSnapshot": "a-snapshot"}, made)

        # An ordinary update asks nobody, and neither does the first one that says all four.
        cloud.describe_stacks.reset_mock()
        update(made, dict(made))
        update({"Kind": "enough", "Hosting": "one"}, made)
        cloud.describe_stacks.assert_not_called()
        # Where AWS does not say, the data stays where it is.
        cloud.describe_stacks.side_effect = RuntimeError("AccessDenied")
        with self.assertRaisesRegex(ValueError, "stays one"):
            self.it.act({"RequestType": "Update", "StackId": "arn:stack", "ResourceProperties": {**made, "Hosting": "many"}, "OldResourceProperties": made})

    def test_a_release_file_is_stored_only_when_it_is_the_right_one(self):
        with mock.patch.object(self.it.urllib.request, "urlopen", return_value=reply(b"something else")):
            with self.assertRaisesRegex(ValueError, "not the file"):
                self.it.release(self.props)
        self.assertEqual(self.aws["s3"].files, {})
        with mock.patch.object(self.it.urllib.request, "urlopen", return_value=reply(self.good)):
            self.it.release(self.props)
        self.assertEqual(self.aws["s3"].files[("release", "v1.0.0/harbor.zip")], self.good)

    def test_a_file_already_there_is_not_fetched(self):
        self.aws["s3"].files[("release", "v1.0.0/harbor.zip")] = self.good
        with mock.patch.object(self.it.urllib.request, "urlopen", side_effect=AssertionError("fetched")):
            self.it.release(self.props)

    def test_only_the_demo_may_make_databases(self):
        for demo, wanted in (("on", "ALTER ROLE harbor_owner CREATEDB"), ("off", "ALTER ROLE harbor_owner NOCREATEDB")):
            self.aws["rds-data"].reset_mock()
            self.it.database_users({"Cluster": "c", "Secret": "s", "Demo": demo})
            sent = [c.kwargs["sql"] for c in self.aws["rds-data"].execute_statement.call_args_list]
            self.assertIn(wanted, sent)
            self.assertEqual(sum("ALTER ROLE" in s for s in sent), 1)
            self.assertFalse(any("CREATEROLE" in s or "ADMIN" in s for s in sent))

    def test_a_server_with_many_teams_is_closed_to_their_users_and_its_owner_makes_them(self):
        self.it.database_users({"Cluster": "c", "Secret": "s", "Demo": "off", "Hosting": "many"})
        sent = [c.kwargs["sql"] for c in self.aws["rds-data"].execute_statement.call_args_list]
        for wanted in ("ALTER ROLE harbor_owner CREATEDB CREATEROLE", "REVOKE ALL ON DATABASE harbor FROM PUBLIC", "GRANT CONNECT ON DATABASE harbor TO harbor_app"):
            self.assertIn(wanted, sent)

    def test_teams_left_over_are_carried_on_by_another_run_and_only_the_last_one_answers(self):
        event = {"RequestType": "Update", "ResourceProperties": {"Kind": "migrate"}, "ResponseURL": "https://example.com", "StackId": "s", "RequestId": "r", "LogicalResourceId": "Migration"}
        context = types.SimpleNamespace(log_group_name="log", function_name="harbor-test-helper")
        run = self.aws["lambda"].invoke
        run.side_effect = lambda **_: {"Payload": io.BytesIO(b'{"more": true}')}
        with mock.patch.object(self.it.urllib.request, "urlopen", side_effect=AssertionError("answered")):
            self.it.handler(event, context)
        again = run.call_args.kwargs
        self.assertEqual((again["FunctionName"], again["InvocationType"], json.loads(again["Payload"])), ("harbor-test-helper", "Event", event))
        run.reset_mock(side_effect=True)
        run.side_effect = lambda **_: {"Payload": io.BytesIO(b'{"more": false}')}
        self.assertEqual(self.answer(event)["Status"], "SUCCESS")
        self.assertEqual(run.call_count, 1)

    def test_a_team_that_cannot_be_updated_stops_the_release_and_is_named(self):
        self.aws["lambda"].invoke.return_value = {"FunctionError": "Unhandled", "Payload": io.BytesIO(b'{"errorMessage": "The team tidewater could not be updated, so the release stops here: bad column"}')}
        told = self.answer({"RequestType": "Update", "ResourceProperties": {"Kind": "migrate"}})
        self.assertEqual((told["Status"], "tidewater" in told["Reason"]), ("FAILED", True))
        self.assertEqual(self.aws["lambda"].invoke.call_count, 1)

    def answer(self, event):
        sent = []
        with mock.patch.object(self.it.urllib.request, "urlopen", side_effect=lambda r, **_: sent.append(json.loads(r.data)) or mock.MagicMock()):
            self.it.handler({"StackId": "s", "RequestId": "r", "LogicalResourceId": "Migration", "ResponseURL": "https://example.com", **event}, types.SimpleNamespace(log_group_name="log"))
        return sent[0]

    def test_a_failed_migration_fails_the_update_and_never_a_delete(self):
        self.aws["lambda"].invoke.return_value = {"FunctionError": "Unhandled", "Payload": io.BytesIO(b'{"errorMessage": "bad column"}')}
        told = self.answer({"RequestType": "Update", "ResourceProperties": {"Kind": "migrate"}})
        self.assertEqual(told["Status"], "FAILED")
        self.assertIn("bad column", told["Reason"])
        self.assertEqual(self.answer({"RequestType": "Delete", "ResourceProperties": {"Kind": "migrate"}})["Status"], "SUCCESS")


class Mailer(unittest.TestCase):
    def setUp(self):
        self.it, self.aws = load("mailer", FILES="files", FROM="Harbor <no-reply@app.example.com>")
        self.files, self.ses = self.aws["s3"], self.aws["sesv2"]
        self.files.exceptions = types.SimpleNamespace(NoSuchKey=Missing)
        self.files.delete_object = lambda Bucket, Key: self.files.files.pop((Bucket, Key), None)

        class Refused(Exception):
            response = {"Error": {"Code": "BadRequestException"}}

        self.refused = Refused
        self.ses.exceptions.BadRequestException = Refused
        self.files.files[("files", "mail/requests/1.json")] = json.dumps({"to": "ada@example.com", "subject": "Hello", "text": "Line"}).encode()
        self.event = {"Records": [{"body": json.dumps({"Records": [{"s3": {"object": {"key": "mail/requests/1.json"}}}]})}]}

    def test_an_email_is_sent_once_from_our_own_address(self):
        self.it.handler(self.event, None)
        self.it.handler(self.event, None)
        self.ses.send_email.assert_called_once()
        sent = self.ses.send_email.call_args.kwargs
        self.assertEqual((sent["FromEmailAddress"], sent["Destination"]), ("Harbor <no-reply@app.example.com>", {"ToAddresses": ["ada@example.com"]}))

    def test_one_that_ses_never_takes_is_dropped_and_any_other_trouble_is_tried_again(self):
        self.ses.send_email.side_effect = RuntimeError("too fast")
        with self.assertRaises(RuntimeError):
            self.it.handler(self.event, None)
        self.assertEqual(len(self.files.files), 1)
        self.ses.send_email.side_effect = self.refused
        self.it.handler(self.event, None)
        self.assertEqual(self.files.files, {})


class Updater(unittest.TestCase):
    template = b'{"new": "template"}'

    def setUp(self):
        self.it, self.aws = load("updater", STACK="arn:stack", VERSION="v1.0.0", FILES="files", RELEASE="release", DEPLOY_ROLE="arn:role", AUTO="off", DAY="sun", HOUR="3", TIMEZONE="America/New_York", AWS_REGION="us-east-1", NAME="harbor-test", HOST="harbor.example.com", ALERTS="arn:aws:sns:harbor-alerts", TARGET="d1.cloudfront.net")
        self.cfn = self.aws["cloudformation"]
        self.cfn.describe_stacks.return_value = {"Stacks": [{"StackStatus": "UPDATE_COMPLETE", "Parameters": [{"ParameterKey": "AdminEmail"}], "Outputs": [{"OutputKey": "FailingAlarm", "OutputValue": "arn:alarm"}]}]}
        self.cfn.get_template_summary.return_value = {"Parameters": [{"ParameterKey": "AdminEmail"}, {"ParameterKey": "NewOne"}]}
        self.cfn.describe_change_set.return_value = {"Status": "CREATE_COMPLETE", "Changes": []}
        self.latest = {"version": "v1.1.0", "sha256": hashlib.sha256(self.template).hexdigest()}
        self.real = self.it.AUTHORITY
        self.signed()
        fetch = mock.patch.object(self.it, "fetch", side_effect=self.fetched)
        fetch.start()
        self.addCleanup(fetch.stop)
        self.line = mock.MagicMock()
        self.line.sock.getpeercert.return_value = {"notAfter": "Jan 31 00:00:00 2030 GMT"}
        self.line.getresponse.return_value = types.SimpleNamespace(status=200, read=lambda *_: b'{"version": "v1.0.0"}')
        line = mock.patch.object(self.it.http.client, "HTTPSConnection", return_value=self.line)
        line.start()
        self.addCleanup(line.stop)
        self.subscribed = ["arn:aws:sns:one", "PendingConfirmation", "Deleted"]
        sns, rds = mock.MagicMock(), mock.MagicMock()
        sns.get_paginator.return_value.paginate.side_effect = lambda **_: [{"Subscriptions": [{"SubscriptionArn": s} for s in self.subscribed]}]
        moment = datetime.datetime(2030, 1, 6, 8, 7, tzinfo=datetime.timezone.utc)
        rds.describe_db_clusters.return_value = {"DBClusters": [{"EarliestRestorableTime": moment, "LatestRestorableTime": moment, "BackupRetentionPeriod": 35}]}
        self.aws.update(sns=sns, rds=rds)

    RELEASES, GITHUB = "https://github.com/CoderHelm/harbor/.github/workflows/release.yml@refs/tags/", "https://token.actions.githubusercontent.com"

    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.dir.cleanup)
        cls.bundles = {}

    def signed(self, by=RELEASES + "v1.1.0", told=GITHUB, sums=None):
        """Has the list of files signed by this workflow, with an authority made for these tests."""
        self.sums = sums or f"{hashlib.sha256(self.template).hexdigest()}  harbor.json\n{'0' * 64}  harbor.zip\n".encode()
        dir, key = pathlib.Path(self.dir.name), (by, told, self.sums)
        if key not in self.bundles:
            (dir / "sums").write_bytes(self.sums)
            subprocess.run([pathlib.Path(__file__).parent / "sign.sh", dir, "sums", by, told], check=True, capture_output=True)
            self.bundles[key] = (dir / "sums.sigstore.json").read_bytes()
        self.bundle = self.bundles[key]
        public = subprocess.run(["openssl", "pkey", "-pubin", "-in", dir / "authority.pub", "-outform", "der"], check=True, capture_output=True).stdout
        self.it.AUTHORITY = public[-97:]

    def fetched(self, url, _limit):
        name = url.rsplit("/", 1)[1]
        if name == "SHA256SUMS.sigstore.json" and self.bundle is None:
            raise self.it.urllib.error.HTTPError(url, 404, "Not Found", None, None)
        return {"latest.json": json.dumps(self.latest).encode(), "harbor.json": self.template, "SHA256SUMS": self.sums, "SHA256SUMS.sigstore.json": self.bundle}[name]

    def installed(self):
        return json.loads(self.aws["s3"].files[("files", "updates/install.json")])

    def test_what_aws_knows_about_the_install_is_written_down(self):
        self.it.handler({}, None)
        found = self.installed()
        self.assertEqual(found["address"], {"problem": None, "host": "harbor.example.com", "target": "d1.cloudfront.net", "answers": True, "certificate_until": "2030-01-31T00:00:00+00:00"})
        self.assertEqual(found["alarms"], {"problem": None, "topic": "harbor-alerts", "confirmed": 1, "waiting": 1})
        self.assertEqual(found["backups"], {"problem": None, "oldest": "2030-01-06T08:07:00+00:00", "newest": "2030-01-06T08:07:00+00:00", "days": 35})
        self.assertNotIn("@", json.dumps(found))

    def test_one_thing_that_is_not_known_hides_nothing_else(self):
        self.aws["sns"].get_paginator.side_effect = Missing("AccessDenied")
        self.line.connect.side_effect = ssl.SSLCertVerificationError("certificate has expired")
        self.it.handler({}, None)
        found = self.installed()
        self.assertEqual(found["alarms"], {"problem": "AccessDenied", "since": found["checked_at"]})
        self.assertFalse(found["address"]["answers"])
        self.assertIn("expired", found["address"]["problem"])
        self.assertEqual(found["backups"]["days"], 35)
        self.assertEqual(self.it.read_status()["state"], "available")

    def test_how_long_a_step_waits_is_kept_until_it_is_done(self):
        self.subscribed = ["PendingConfirmation"]
        long_ago = "2020-01-01T00:00:00+00:00"
        self.it.handler({}, None)
        self.assertEqual(self.installed()["alarms"]["since"], self.installed()["checked_at"])
        self.aws["s3"].files[("files", "updates/install.json")] = json.dumps({"alarms": {"since": long_ago}}).encode()
        self.it.handler({}, None)
        self.assertEqual(self.installed()["alarms"]["since"], long_ago)
        self.subscribed = ["arn:aws:sns:one"]
        self.it.handler({}, None)
        self.assertNotIn("since", self.installed()["alarms"])

    def test_an_address_that_belongs_to_something_else_is_not_harbor(self):
        self.line.getresponse.return_value = types.SimpleNamespace(status=200, read=lambda *_: b"<html>")
        self.it.handler({}, None)
        self.assertFalse(self.installed()["address"]["answers"])

    def test_asking_for_a_look_never_starts_an_update(self):
        with mock.patch.dict(os.environ, AUTO="on"), mock.patch.object(self.it, "window_is_open", return_value=True):
            self.request({"look": True})
        self.assertEqual(self.installed()["alarms"]["confirmed"], 1)
        self.cfn.create_change_set.assert_not_called()

    def test_a_look_that_cannot_be_written_down_never_stops_an_update(self):
        put = self.aws["s3"].put_object

        def refuse(**kw):
            if kw["Key"] == "updates/install.json":
                raise Missing("SlowDown")
            return put(**kw)

        with mock.patch.object(self.it.s3, "put_object", side_effect=refuse):
            status = self.ask("v1.1.0")
        self.assertNotIn(("files", "updates/install.json"), self.aws["s3"].files)
        self.assertEqual(status["state"], "updating")
        self.cfn.execute_change_set.assert_called_once()

    def ask(self, version):
        return self.request({"version": version, "by": "Ada"})

    def request(self, body):
        self.aws["s3"].files[("files", "updates/requests/1.json")] = json.dumps(body).encode()
        note = {"Records": [{"s3": {"object": {"key": "updates/requests/1.json"}}}]}
        self.it.handler({"Records": [{"body": json.dumps(note)}]}, None)
        return self.it.read_status()

    def test_an_hourly_look_only_looks(self):
        self.it.handler({}, None)
        self.assertEqual((self.it.read_status()["state"], self.it.read_status()["latest"]["version"]), ("available", "v1.1.0"))
        self.cfn.create_change_set.assert_not_called()

    def test_an_admin_starts_an_update_that_is_watched(self):
        self.assertEqual(self.ask("v1.1.0")["state"], "updating")
        made = self.cfn.create_change_set.call_args.kwargs
        self.assertEqual(made["Parameters"], [{"ParameterKey": "AdminEmail", "UsePreviousValue": True}])
        self.assertEqual(made["RoleARN"], "arn:role")
        self.assertEqual(made["RollbackConfiguration"]["MonitoringTimeInMinutes"], 10)
        self.cfn.execute_change_set.assert_called_once()

    def fix(self, want):
        self.aws["s3"].files[("files", "updates/requests/2.json")] = json.dumps({"reader_address": want, "by": "Ada"}).encode()
        note = {"Records": [{"s3": {"object": {"key": "updates/requests/2.json"}}}]}
        self.it.handler({"Records": [{"body": json.dumps(note)}]}, None)
        return self.it.read_status()["reader_address"]

    def test_the_address_of_the_reader_changes_that_one_setting_and_nothing_else(self):
        current = self.cfn.describe_stacks.return_value["Stacks"][0]
        current["Parameters"].append({"ParameterKey": "ReaderAddress", "ParameterValue": "off"})
        self.assertEqual((self.fix("on")["want"], self.fix("on")["detail"]), ("on", ""))
        made = self.cfn.create_change_set.call_args.kwargs
        self.assertEqual(made["Parameters"], [{"ParameterKey": "AdminEmail", "UsePreviousValue": True}, {"ParameterKey": "ReaderAddress", "ParameterValue": "on"}])
        self.assertTrue(made["UsePreviousTemplate"])
        self.assertNotIn("TemplateURL", made)
        # Not there after AWS was done, so it was taken back.
        self.it.handler({}, None)
        self.assertIn("AWS did not go through", self.it.read_status()["reader_address"]["detail"])
        self.cfn.create_change_set.reset_mock()
        current["Parameters"][1]["ParameterValue"] = "on"
        self.assertEqual(self.fix("on")["detail"], "")
        self.cfn.create_change_set.assert_not_called()
        current["StackStatus"] = "UPDATE_IN_PROGRESS"
        self.assertIn("already changing", self.fix("off")["detail"])

    def test_a_restart_of_the_database_is_told_also_when_releases_were_skipped(self):
        for restarts, told in (({"v0.9.0": 50, "v1.0.0": 40}, None), ({"v1.0.1": 30, "v1.1.0": 10}, 30), ({"v1.1.0": 10}, 10), (None, None), ({"v1.1.0": "soon"}, None)):
            self.latest["restarts"] = restarts
            self.it.handler({}, None)
            self.assertEqual(self.it.read_status()["latest"]["restart_seconds"], told)

    def test_a_changed_template_is_refused(self):
        self.latest["sha256"] = "0" * 64
        status = self.ask("v1.1.0")
        self.assertEqual(status["state"], "problem")
        self.assertIn("not the one that was announced", status["detail"])
        self.cfn.create_change_set.assert_not_called()

    def test_a_release_its_workflow_did_not_sign_is_refused(self):
        def refused(why):
            status = self.ask("v1.1.0")
            self.assertEqual(status["state"], "problem")
            self.assertIn(why, status["detail"])
            self.cfn.create_change_set.assert_not_called()
            self.assertNotIn(("release", "v1.1.0/harbor.json"), self.aws["s3"].files)
        wrong = "The signature of v1.1.0 is not the one"
        for by in (self.RELEASES + "v1.0.9", self.RELEASES.replace("release.yml", "ci.yml") + "v1.1.0", self.RELEASES.replace("tags", "heads") + "v1.1.0", self.RELEASES.replace("CoderHelm", "someone") + "v1.1.0"):
            with self.subTest(by=by):
                self.signed(by=by)
                refused(wrong)
        self.signed(told="https://example.com")
        refused(wrong)
        self.signed()
        own, self.it.AUTHORITY = self.it.AUTHORITY, self.real
        refused(wrong)
        self.it.AUTHORITY = own
        good, self.sums = self.sums, self.sums.replace(b"harbor.zip", b"another.zip")
        refused(wrong)
        self.sums = good
        for bundle in (b"", b"{}", b"null", b'{"verificationMaterial":{"certificate":{"rawBytes":"MAA="}},"messageSignature":{"signature":""}}'):
            self.bundle = bundle
            refused(wrong)
        self.bundle = None
        refused("v1.1.0 is not signed")
        # Signed, and another template than the one in the list.
        self.signed(sums=b"0" * 64 + b"  harbor.json\n")
        refused("not the one that was signed")
        self.signed()
        self.assertEqual(self.ask("v1.1.0")["state"], "updating")

    def test_a_signature_is_checked_as_openssl_makes_it(self):
        dir = pathlib.Path(self.dir.name)
        for name, curve, hashed in (("prime256v1", self.it.P256, "sha256"), ("secp384r1", self.it.P384, "sha384")):
            run = lambda *args, **more: subprocess.run(["openssl", *args], check=True, capture_output=True, **more).stdout
            run("ecparam", "-name", name, "-genkey", "-noout", "-out", dir / "a.key")
            key = run("pkey", "-in", dir / "a.key", "-pubout", "-outform", "der")[-(1 + 2 * curve.size):]
            for n in range(12):
                said = b"word %d" % n
                seal, digest = run("dgst", f"-{hashed}", "-sign", dir / "a.key", input=said), hashlib.new(hashed, said).digest()
                self.assertTrue(curve.signed(key, digest, seal))
                self.assertFalse(curve.signed(key, hashlib.new(hashed, said + b".").digest(), seal))
            zero = bytes.fromhex("3006020100020100")
            self.assertFalse(curve.signed(key, digest, zero))
            self.assertFalse(curve.signed(key[:-1] + bytes([key[-1] ^ 1]), digest, seal))

    def test_an_update_that_would_replace_the_database_is_refused(self):
        self.cfn.describe_change_set.return_value["Changes"] = [{"ResourceChange": {"LogicalResourceId": "Database", "ResourceType": "AWS::RDS::DBCluster", "Action": "Modify", "Replacement": "True"}}]
        self.assertIn("Database", self.ask("v1.1.0")["detail"])
        self.cfn.execute_change_set.assert_not_called()
        self.cfn.delete_change_set.assert_called_once()

    def test_only_the_release_that_was_looked_at_is_applied(self):
        self.assertEqual(self.ask("v1.0.9")["state"], "available")
        self.cfn.create_change_set.assert_not_called()

    def test_how_an_update_ended_is_said(self):
        self.ask("v1.1.0")
        self.cfn.describe_stacks.return_value["Stacks"][0]["StackStatus"] = "UPDATE_ROLLBACK_COMPLETE"
        self.it.handler({}, None)
        self.assertEqual((self.it.read_status()["state"], self.it.read_status()["failed"]), ("taken_back", "v1.1.0"))
        self.ask("v1.1.0")
        self.cfn.describe_stacks.return_value["Stacks"][0]["StackStatus"] = "UPDATE_COMPLETE"
        with mock.patch.dict(os.environ, VERSION="v1.1.0"):
            self.it.handler({}, None)
            self.assertEqual(self.it.read_status()["state"], "current")

    def test_without_a_role_of_its_own_it_leaves_the_stack_alone(self):
        with mock.patch.dict(os.environ, DEPLOY_ROLE="", AUTO="on"), mock.patch.object(self.it, "window_is_open", return_value=True):
            self.it.handler({}, None)
            self.assertIn("people who run it", self.ask("v1.1.0")["detail"])
            self.assertIn("Ask them for the address", self.fix("on")["detail"])
        self.assertEqual(self.cfn.mock_calls, [])

    def test_the_window_is_in_the_clubs_own_time(self):
        sunday = datetime.datetime(2030, 1, 6, 8, 7, tzinfo=datetime.timezone.utc)
        self.assertTrue(self.it.window_is_open(sunday))
        self.assertFalse(self.it.window_is_open(sunday + datetime.timedelta(hours=1)))
        self.assertFalse(self.it.window_is_open(sunday + datetime.timedelta(days=1)))

    def test_automatic_updates_do_not_repeat_a_release_that_was_taken_back(self):
        with mock.patch.dict(os.environ, AUTO="on"), mock.patch.object(self.it, "window_is_open", return_value=True):
            self.it.write_status(state="taken_back", failed="v1.1.0")
            self.it.handler({}, None)
            self.cfn.create_change_set.assert_not_called()
            self.it.write_status(state="current", failed=None)
            self.it.handler({}, None)
            self.cfn.create_change_set.assert_called_once()


if __name__ == "__main__":
    unittest.main()
