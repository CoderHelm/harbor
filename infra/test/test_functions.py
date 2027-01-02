"""The helper and the updater, with AWS replaced by small fakes."""
import base64
import contextlib
import datetime
import hashlib
import http.server
import importlib.util
import io
import json
import tempfile
import threading
import time
import subprocess
import os
import pathlib
import ssl
import sys
import types
import unittest
import urllib.error
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent.parent / "functions"


class Missing(Exception):
    """What boto3 raises for a file that is not there, unless a test names another reason."""

    def __init__(self, why="", code="NoSuchKey"):
        super().__init__(why)
        self.response = {"Error": {"Code": code}}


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
    def client(service, **given):
        made.setdefault("given", []).append((service, given))
        return made.setdefault(service, Bucket() if service == "s3" else mock.MagicMock())

    boto3.client = client
    config = types.ModuleType("botocore.config")
    config.Config = lambda **_: None
    with mock.patch.dict(sys.modules, {"boto3": boto3, "botocore": types.ModuleType("botocore"), "botocore.config": config}):
        spec = importlib.util.spec_from_file_location(name, HERE / f"{name}.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    os.environ.update(environment)
    return module, made


def reply(body):
    return mock.MagicMock(__enter__=lambda s: types.SimpleNamespace(read=lambda *_: body, read1=io.BytesIO(body).read), __exit__=lambda *_: False)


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

    def walls(self, *there, name="harbor-test", hidden=0):
        """AWS's list of firewalls, which knows only what was made. Each change gives a new token."""
        def refused(why):
            error = Exception(why)
            error.response = {"Error": {"Code": why}}
            return error

        waf = self.it.boto3.client("wafv2")
        kept, state = list(there), {"n": 0, "hidden": hidden}

        def list_web_acls(Scope, Limit, NextMarker=None):
            self.assertEqual(Scope, "CLOUDFRONT")
            if state["hidden"] and kept:
                state["hidden"] -= 1
                return {"WebACLs": []}
            # Two pages, so that a later one is read too.
            return {"WebACLs": kept[1:]} if NextMarker else {"WebACLs": kept[:1], "NextMarker": "more"}

        def create_web_acl(Scope, Name, Tags, **rules):
            if any(w["Name"] == Name for w in kept):
                raise refused("WAFDuplicateItemException")
            kept.append({"Name": Name, "Id": "1", "ARN": f"arn:{Name}", "LockToken": "t0"})

        def held(Name, LockToken):
            one = next(w for w in kept if w["Name"] == Name)
            if one["LockToken"] != LockToken:
                raise refused("WAFOptimisticLockException")
            return one

        def update_web_acl(Scope, Name, Id, LockToken, **rules):
            state["n"] += 1
            held(Name, LockToken)["LockToken"] = f"t{state['n']}"

        def delete_web_acl(Scope, Name, Id, LockToken):
            kept.remove(held(Name, LockToken))

        for f in (list_web_acls, create_web_acl, update_web_acl, delete_web_acl):
            getattr(waf, f.__name__).side_effect = f
        return waf, kept, refused

    WALL = {"RequestType": "Create", "ResourceProperties": {"Kind": "wall", "Wall": '{"Rules": [{"Priority": 0}]}', "Tags": [{"Key": "harbor:install", "Value": "harbor-test"}]}}
    OTHER = {"Name": "harbor-test2", "Id": "9", "ARN": "arn:other", "LockToken": "o"}

    def test_the_firewall_of_another_region_is_made_once_and_changed_in_place(self):
        waf, kept, refused = self.walls(dict(self.OTHER), hidden=1)
        with mock.patch.object(self.it.time, "sleep"):
            self.assertEqual(self.it.act(self.WALL), {"Arn": "arn:harbor-test"})
            waf.create_web_acl.assert_called_once()
            waf.update_web_acl.assert_not_called()
            # The same step again, as AWS does when it heard nothing: the one that is there, with the whole list of rules.
            self.assertEqual(self.it.act(self.WALL), {"Arn": "arn:harbor-test"})
            self.assertEqual(self.it.act({**self.WALL, "RequestType": "Update"}), {"Arn": "arn:harbor-test"})
        waf.create_web_acl.assert_called_once()
        self.assertEqual(waf.update_web_acl.call_args.kwargs["Rules"], [{"Priority": 0}])
        waf.delete_web_acl.assert_not_called()
        self.assertEqual([w["Name"] for w in kept], ["harbor-test2", "harbor-test"])

    def test_a_firewall_somebody_changed_meanwhile_is_read_again(self):
        waf, kept, refused = self.walls({"Name": "harbor-test", "Id": "1", "ARN": "arn:harbor-test", "LockToken": "t0"})
        real, tries = waf.update_web_acl.side_effect, []

        def late(**asked):
            tries.append(asked["LockToken"])
            if len(tries) == 1:
                kept[0]["LockToken"] = "new"
            return real(**asked)

        waf.update_web_acl.side_effect = late
        with mock.patch.object(self.it.time, "sleep"):
            self.it.act(self.WALL)
            self.assertEqual(tries, ["t0", "new"])
            # Anything AWS will not take is said at once, and the old rules stay.
            waf.update_web_acl.side_effect = refused("WAFInvalidParameterException")
            with self.assertRaisesRegex(Exception, "WAFInvalidParameter"):
                self.it.act(self.WALL)
        waf.delete_web_acl.assert_not_called()

    def test_the_firewall_goes_with_the_install_and_one_that_stays_is_named(self):
        gone = {**self.WALL, "RequestType": "Delete"}
        waf, kept, refused = self.walls(dict(self.OTHER), {"Name": "harbor-test", "Id": "1", "ARN": "arn:harbor-test", "LockToken": "t0"})
        real = waf.delete_web_acl.side_effect
        waf.delete_web_acl.side_effect = [refused("WAFAssociatedItemException"), refused("WAFAssociatedItemException"), mock.DEFAULT]
        with mock.patch.object(self.it.time, "sleep") as slept:
            self.it.act(gone)
            self.assertEqual(waf.delete_web_acl.call_count, 3)
            self.assertEqual(waf.delete_web_acl.call_args.kwargs["Name"], "harbor-test")
            waf.delete_web_acl.side_effect = real
            self.it.act(gone)
            self.assertEqual([w["Name"] for w in kept], ["harbor-test2"])
            # Nothing is there any more, which is well.
            self.it.act(gone)
            kept.append({"Name": "harbor-test", "Id": "1", "ARN": "arn:harbor-test", "LockToken": "t0"})
            waf.delete_web_acl.side_effect = refused("WAFAssociatedItemException")
            slept.reset_mock()
            with mock.patch.object(self.it.urllib.request, "urlopen") as sent:
                self.it.handler({**gone, "StackId": "s", "RequestId": "r", "LogicalResourceId": "AwayWall", "ResponseURL": "https://example.com"}, mock.MagicMock())
        said = json.loads(sent.call_args.args[0].data)
        # The uninstall goes on, well within the time AWS gives a function.
        self.assertEqual(said["Status"], "SUCCESS")
        self.assertIn("The firewall harbor-test in us-east-1 stayed", said["Reason"])
        self.assertLess(sum(c.args[0] for c in slept.call_args_list), 600)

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

    def files_end(self, pages, seconds=0.0, refused=(), **props):
        """Deletes a stack with so many files on each page of the list. `seconds` is what a page takes."""
        store, clock = mock.MagicMock(), types.SimpleNamespace(now=1000.0)

        def listed(**_):
            for n in range(pages):
                yield {"Contents": [{"Key": f"photos/{n}-{i}"} for i in range(1000)]}
                clock.now += seconds

        store.get_paginator.return_value.paginate.side_effect = listed
        store.delete_objects.side_effect = lambda **_: {"Errors": [{"Key": k, "Code": "AccessDenied"} for k in refused]}
        self.it.s3 = store
        with mock.patch.object(self.it.time, "monotonic", side_effect=lambda: clock.now), mock.patch("builtins.print") as said:
            told = self.answer({"RequestType": "Delete", "ResourceProperties": {"Kind": "files", "Keep": "false", **props}})
        # A stack must always be deletable.
        self.assertEqual(told["Status"], "SUCCESS")
        gone = [o["Key"] for call in store.delete_objects.call_args_list for o in call.kwargs["Delete"]["Objects"]]
        self.assertTrue(all(len(call.kwargs["Delete"]["Objects"]) <= 1000 for call in store.delete_objects.call_args_list))
        return store, gone, " ".join(str(call.args[0]) for call in said.call_args_list)

    def test_the_files_go_a_thousand_at_a_time_and_then_the_bucket(self):
        store, gone, _ = self.files_end(pages=20)
        self.assertEqual((len(gone), len(set(gone)), store.delete_objects.call_count), (20_000, 20_000, 20))
        store.delete_object.assert_not_called()
        store.delete_bucket.assert_called_once_with(Bucket="files")
        store, _, _ = self.files_end(pages=2, Keep="true")
        self.assertEqual(store.mock_calls, [])

    def test_files_that_take_too_long_end_in_time_for_an_answer(self):
        """AWS waits 890 seconds for the answer. What is not gone by then is said, and the bucket stays with it."""
        store, gone, said = self.files_end(pages=200, seconds=10)
        self.assertTrue(70_000 <= len(gone) <= 90_000, len(gone))
        store.delete_bucket.assert_not_called()
        self.assertIn("not all of it is deleted", said)

    def test_a_file_that_s3_keeps_is_said_and_the_bucket_stays(self):
        store, _, said = self.files_end(pages=1, refused=["photos/0-7"])
        store.delete_bucket.assert_not_called()
        self.assertIn("photos/0-7", said)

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

    def test_a_release_file_that_is_too_large_or_never_ends_is_given_up(self):
        with mock.patch.object(self.it.urllib.request, "urlopen", side_effect=lambda *_, **__: reply(b"12345")):
            self.assertEqual(self.it.fetch("https://example.com", limit=5), b"12345")
            with self.assertRaisesRegex(ValueError, "larger than it should be"):
                self.it.fetch("https://example.com", limit=4)
        drip = types.SimpleNamespace(read1=lambda _: time.sleep(0.01) or b".")
        with mock.patch.object(self.it.urllib.request, "urlopen", return_value=mock.MagicMock(__enter__=lambda _: drip, __exit__=lambda *_: False)):
            with self.assertRaisesRegex(TimeoutError, "took too long"):
                self.it.fetch("https://example.com", seconds=0.2)

    def fetched(self, comes_at=None, by_hand_at=None, file=None):
        """Asks for a release that cannot be downloaded, or only after so many seconds, and how long that took."""
        clock, told = types.SimpleNamespace(now=1000.0), []

        def sleep(seconds):
            clock.now += seconds
            if by_hand_at is not None and clock.now >= 1000 + by_hand_at:
                self.aws["s3"].files[("release", "v1.0.0/harbor.zip")] = file or self.good

        def download(asked, **_):
            if not isinstance(asked, str):  # the answer to CloudFormation
                return told.append(json.loads(asked.data)) or mock.MagicMock()
            if comes_at is None or clock.now < 1000 + comes_at:
                raise urllib.error.HTTPError("https://example.com", 404, "Not Found", None, None)
            return reply(self.good)

        with mock.patch.object(self.it.time, "monotonic", side_effect=lambda: clock.now), mock.patch.object(self.it.time, "sleep", side_effect=sleep), \
                mock.patch.object(self.it.urllib.request, "urlopen", side_effect=download), mock.patch("builtins.print") as said:
            self.it.handler({"RequestType": "Create", "StackId": "s", "RequestId": "r", "LogicalResourceId": "Release", "ResponseURL": "https://example.com", "ResourceProperties": self.props}, types.SimpleNamespace(log_group_name="log"))
        return told[0], clock.now - 1000, " ".join(str(c.args[0]) for c in said.call_args_list)

    def test_there_is_time_to_put_a_release_file_there_by_hand(self):
        told, took, said = self.fetched(by_hand_at=300)
        self.assertEqual(told["Status"], "SUCCESS")
        self.assertTrue(300 <= took <= 330, took)
        # The log says at once where to put it.
        self.assertIn("release", said)
        self.assertIn("v1.0.0/harbor.zip", said)

    def test_a_download_that_fails_for_a_while_is_tried_again(self):
        told, took, _ = self.fetched(comes_at=60)
        self.assertEqual((told["Status"], self.aws["s3"].files[("release", "v1.0.0/harbor.zip")]), ("SUCCESS", self.good))
        self.assertTrue(took <= 90, took)

    def test_a_release_file_that_never_comes_or_is_another_one_stops_the_install_in_time(self):
        for given in ({}, {"by_hand_at": 100, "file": b"another"}):
            with self.subTest(given):
                told, took, _ = self.fetched(**given)
                self.assertEqual(told["Status"], "FAILED")
                self.assertIn("harbor.zip", told["Reason"])
                self.assertIn("HTTP Error 404", told["Reason"])
                # CloudFormation waits 890 seconds for the answer.
                self.assertTrue(500 <= took <= 700, took)

    def test_a_download_that_breaks_off_is_tried_again(self):
        """Half a file is not another file, and no reason to stop the install."""
        good = self.good
        for chunked in (False, True):
            with self.subTest(chunked=chunked):
                asked = []

                class Breaks(http.server.BaseHTTPRequestHandler):
                    protocol_version = "HTTP/1.1"

                    def do_GET(self):
                        asked.append(self.path)
                        body = good if len(asked) > 1 else good[:3]
                        self.send_response(200)
                        self.send_header(*(("Transfer-Encoding", "chunked") if chunked else ("Content-Length", str(len(good)))))
                        self.end_headers()
                        self.wfile.write(b"%x\r\n%s\r\n" % (len(good), body) + b"0\r\n\r\n" if chunked and len(asked) > 1 else b"%x\r\n%s" % (len(good), body) if chunked else body)
                        self.close_connection = True

                    def log_message(self, *_):
                        pass
                server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Breaks)
                threading.Thread(target=server.serve_forever, daemon=True).start()
                self.aws["s3"].files.clear()
                try:
                    with mock.patch.object(self.it.time, "sleep"), mock.patch("builtins.print"):
                        self.it.release({**self.props, "Source": f"http://127.0.0.1:{server.server_port}"})
                finally:
                    server.shutdown()
                    server.server_close()
                self.assertEqual((len(asked), self.aws["s3"].files[("release", "v1.0.0/harbor.zip")]), (2, good))

    def test_a_download_that_hangs_is_given_up_in_time_too(self):
        clock = types.SimpleNamespace(now=1000.0)
        drip = types.SimpleNamespace(read1=lambda _: setattr(clock, "now", clock.now + 5) or b".")
        wait = lambda seconds: setattr(clock, "now", clock.now + seconds)
        with mock.patch.object(self.it.time, "monotonic", side_effect=lambda: clock.now), mock.patch.object(self.it.time, "sleep", side_effect=wait), mock.patch("builtins.print"), \
                mock.patch.object(self.it.urllib.request, "urlopen", return_value=mock.MagicMock(__enter__=lambda _: drip, __exit__=lambda *_: False)):
            with self.assertRaisesRegex(RuntimeError, "took too long"):
                self.it.release(self.props)
        # CloudFormation waits 890 seconds for the answer.
        self.assertTrue(600 <= clock.now - 1000 <= 870, clock.now)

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


def der(kind, content):
    size = len(content)
    long = size.to_bytes((size.bit_length() + 7) // 8)
    return bytes([kind]) + (bytes([size]) if size < 0x80 else bytes([0x80 + len(long)]) + long) + content


class Updater(unittest.TestCase):
    template, program = b'{"new": "template"}', b"the program"

    def setUp(self):
        self.it, self.aws = load("updater", STACK="arn:stack", VERSION="v1.0.0", FILES="files", RELEASE="release", DEPLOY_ROLE="arn:role", AUTO="off", DAY="sun", HOUR="3", TIMEZONE="America/New_York", AWS_REGION="us-east-1", NAME="harbor-test", HOST="harbor.example.com", ALERTS="arn:aws:sns:harbor-alerts", TARGET="d1.cloudfront.net")
        self.cfn = self.aws["cloudformation"]
        self.cfn.describe_stacks.return_value = {"Stacks": [{"StackStatus": "UPDATE_COMPLETE", "Parameters": [{"ParameterKey": "AdminEmail"}], "Outputs": [{"OutputKey": "FailingAlarm", "OutputValue": "arn:alarm"}]}]}
        self.cfn.get_template_summary.return_value = {"Parameters": [{"ParameterKey": "AdminEmail"}, {"ParameterKey": "NewOne"}]}
        self.cfn.describe_change_set.return_value = {"Status": "CREATE_COMPLETE", "Changes": []}
        self.latest = {"version": "v1.1.0", "sha256": hashlib.sha256(self.template).hexdigest()}
        self.real = self.it.AUTHORITIES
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
        sts, self.sessions = mock.MagicMock(), 0
        sts.assume_role.side_effect = self.session
        self.aws.update(sns=sns, rds=rds, sts=sts)

    def session(self, **_):
        self.sessions += 1
        return {"Credentials": {"AccessKeyId": "id", "SecretAccessKey": "key", "SessionToken": f"session {self.sessions}"}}

    RELEASES, GITHUB = "https://github.com/CoderHelm/harbor/.github/workflows/release.yml@refs/tags/", "https://token.actions.githubusercontent.com"

    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.dir.cleanup)
        cls.bundles = {}

    # The repository, the ref, the repository's number and what started the run.
    RUN = ("https://github.com/CoderHelm/harbor", "refs/tags/v1.1.0", "1506397005", "push")

    def signed(self, by=None, told=GITHUB, sums=None, run=None):
        """Has the list of files signed by this workflow, with an authority made for these tests. Without arguments it is a good release, whatever a test changes in it later."""
        self.good = not (by or sums or run) and told == self.GITHUB
        version = self.latest["version"]
        by, run = by or self.RELEASES + version, run or (self.RUN[0], f"refs/tags/{version}", *self.RUN[2:])
        hashed = {"harbor.json": self.template, "latest.json": json.dumps(self.latest).encode(), "harbor.zip": self.program}
        self.sums = sums or "".join(f"{hashlib.sha256(body).hexdigest()}  {name}\n" for name, body in hashed.items()).encode()
        dir, key = pathlib.Path(self.dir.name), (by, told, self.sums, run)
        if key not in self.bundles:
            (dir / "sums").write_bytes(self.sums)
            subprocess.run([pathlib.Path(__file__).parent / "sign.sh", dir, "sums", by, told, "", "\n".join(run)], check=True, capture_output=True)
            self.bundles[key] = (dir / "sums.sigstore.json").read_bytes()
        self.bundle = self.bundles[key]
        public = subprocess.run(["openssl", "pkey", "-pubin", "-in", dir / "authority.pub", "-outform", "der"], check=True, capture_output=True).stdout
        self.it.AUTHORITIES = [public[-97:]]

    def fetched(self, url, _limit, seconds=60):
        name = url.rsplit("/", 1)[1]
        if self.good and name.startswith("SHA256SUMS"):
            self.signed()
        if name == "SHA256SUMS.sigstore.json" and self.bundle is None:
            raise self.it.urllib.error.HTTPError(url, 404, "Not Found", None, None)
        return {"latest.json": json.dumps(self.latest).encode(), "harbor.json": self.template, "harbor.zip": self.program, "SHA256SUMS": self.sums, "SHA256SUMS.sigstore.json": self.bundle}[name]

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
        # A role that is handed over stays with the stack for good. A session does not.
        self.assertNotIn("RoleARN", made)
        sessions = [given["aws_session_token"] for service, given in self.aws["given"] if service == "cloudformation" and "aws_session_token" in given]
        self.assertEqual(sessions, ["session 1", "session 2"])
        self.assertEqual(self.aws["sts"].assume_role.call_args.kwargs["RoleArn"], "arn:role")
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
        self.assertIn("AWS couldn't make this change", self.it.read_status()["reader_address"]["detail"])
        self.cfn.create_change_set.reset_mock()
        current["Parameters"][1]["ParameterValue"] = "on"
        self.assertEqual(self.fix("on")["detail"], "")
        self.cfn.create_change_set.assert_not_called()
        current["StackStatus"] = "UPDATE_IN_PROGRESS"
        self.assertIn("Another change is in progress", self.fix("off")["detail"])

    def domain(self, act, *knows, zone=None, domain="tidewater.example"):
        """Asks about a domain for email as Harbor does. `knows` is what SES says of it, one answer after the other."""
        ses, dns = self.aws["sesv2"], self.aws["route53"] = mock.MagicMock(), mock.MagicMock()
        ses.get_email_identity.side_effect = [it or Missing("unknown", "NotFoundException") for it in knows]
        ses.get_account.return_value = {"ProductionAccessEnabled": False, "SendingEnabled": True, "SendQuota": {"Max24HourSend": 200.0}, "Details": {"ContactLanguage": "EN", "AdditionalContactEmailAddresses": ["ada@tidewater.example"]}}
        dns.get_hosted_zone.return_value = {"HostedZone": {"Name": f"{zone}.", "Config": {"PrivateZone": False}}}
        dns.change_resource_record_sets.side_effect = [Missing("Tried to create resource record set but it already exists", "InvalidChangeBatch"), {}]
        self.aws["s3"].files[("files", "updates/requests/3.json")] = json.dumps({"email": {"id": "q1", "domain": domain, "act": act}}).encode()
        with mock.patch.dict(os.environ, {"ZONE": "Z1" if zone else "", "AWS_REGION": "us-east-1"}):
            self.it.handler({"Records": [{"body": json.dumps({"Records": [{"s3": {"object": {"key": "updates/requests/3.json"}}}]})}]}, None)
        return json.loads(self.aws["s3"].files[("files", f"updates/email/{domain}.json")]), ses, dns

    KNOWN = {"VerifiedForSendingStatus": False, "DkimAttributes": {"Status": "PENDING", "Tokens": ["a1", "b2"], "SigningHostedZone": "dkim.eu-south-2.amazonses.com", "SigningAttributesOrigin": "AWS_SES"}}

    def test_a_domain_for_email_is_made_once_and_its_records_are_written_down(self):
        made, ses, dns = self.domain("make", None, self.KNOWN)
        self.assertEqual([c.kwargs["EmailIdentity"] for c in ses.create_email_identity.call_args_list], ["tidewater.example"])
        self.assertEqual(ses.create_email_identity.call_args.kwargs["Tags"][0]["Key"], "harbor:install")
        self.assertEqual(made["identity"], {"verified": False, "status": "PENDING", "records": [
            {"name": "a1._domainkey.tidewater.example", "value": "a1.dkim.eu-south-2.amazonses.com"}, {"name": "b2._domainkey.tidewater.example", "value": "b2.dkim.eu-south-2.amazonses.com"}]})
        self.assertEqual(made["account"], {"everyone": False, "sending": True, "a_day": 200, "review": None, "region": "us-east-1"})
        self.assertEqual((made["asked"], made["problem"], made["zone"]), ("q1", None, None))
        self.assertNotIn("ada@", json.dumps(made))
        dns.change_resource_record_sets.assert_not_called()
        # Somebody waits for it, and it is no reason to look for a release.
        self.cfn.describe_stacks.assert_not_called()

    def test_a_domain_that_is_in_ses_is_only_read(self):
        for act in ("make", "look"):
            self.domain(act, self.KNOWN)[1].create_email_identity.assert_not_called()
        found, ses, _ = self.domain("look", None)
        self.assertIsNone(found["identity"])
        ses.create_email_identity.assert_not_called()
        # Somebody brought a key of their own, so the names there are no records to add.
        own = {"VerifiedForSendingStatus": True, "DkimAttributes": {"Status": "SUCCESS", "Tokens": ["mine"], "SigningAttributesOrigin": "EXTERNAL"}}
        self.assertEqual(self.domain("look", own)[0]["identity"], {"verified": True, "status": "SUCCESS", "records": []})

    def test_the_records_go_only_into_the_zone_they_belong_to_and_change_nothing_there(self):
        found, _, dns = self.domain("records", self.KNOWN, zone="tidewater.example")
        self.assertEqual((found["zone"], found["problem"]), ("tidewater.example", None))
        # The first is there already, and the other is added all the same.
        changes = [c.kwargs["ChangeBatch"]["Changes"] for c in dns.change_resource_record_sets.call_args_list]
        self.assertEqual([c["Action"] for one in changes for c in one], ["CREATE", "CREATE"])
        self.assertEqual(changes[1][0]["ResourceRecordSet"], {"Name": "b2._domainkey.tidewater.example", "Type": "CNAME", "TTL": 1800, "ResourceRecords": [{"Value": "b2.dkim.eu-south-2.amazonses.com"}]})
        for zone in ("other.example", "water.example", None):
            found, _, dns = self.domain("records", self.KNOWN, zone=zone)
            self.assertIsNone(found["zone"])
            self.assertIn("add them where the domain is managed", found["problem"])
            dns.change_resource_record_sets.assert_not_called()

    def test_what_aws_refuses_is_said_and_not_taken_for_done(self):
        with mock.patch.object(self.it, "add_records", side_effect=Missing("not authorized", "AccessDenied")):
            self.assertIn("not authorized", self.domain("records", self.KNOWN, zone="tidewater.example")[0]["problem"])
        dns = self.aws["route53"] = mock.MagicMock()
        dns.change_resource_record_sets.side_effect = Missing("no", "AccessDenied")
        with mock.patch.dict(os.environ, {"ZONE": "Z1"}), self.assertRaises(Missing):
            self.it.add_records([{"name": "a", "value": "x"}])

    def test_what_is_no_domain_reaches_neither_ses_nor_a_file(self):
        before = dict(self.aws["s3"].files)
        for ask in [{"domain": d, "act": "make"} for d in ("../status", "ada@tidewater.example", "localhost", "a..example", "Tidewater.example", "x.1", "", None, "tidewater.example\n")] + [{"domain": "tidewater.example", "act": "delete"}]:
            with self.assertRaises(ValueError):
                self.it.email(ask)
        self.assertEqual(self.aws["s3"].files, before)

    def look_for_a_release(self, fails=None):
        """What the hourly look finds, or what goes wrong when it asks for the release."""
        with mock.patch.object(self.it, "latest", side_effect=fails) if fails else contextlib.nullcontext():
            self.it.handler({}, None)
        return self.it.read_status()

    def test_a_look_that_went_well_clears_the_error_of_an_earlier_look(self):
        status = self.look_for_a_release(RuntimeError("HTTP Error 503"))
        self.assertEqual(status["state"], "current")
        self.assertIn("HTTP Error 503", status["detail"])
        status = self.look_for_a_release()
        self.assertEqual((status["state"], status["detail"]), ("available", ""))

    def test_what_is_said_about_an_update_outlives_a_look_that_failed(self):
        self.cfn.describe_stacks.return_value["Stacks"][0]["StackStatus"] = "UPDATE_ROLLBACK_FAILED"
        for state in ("needs_rights", "taken_back", "stuck"):
            said = {"state": state, "detail": f"words of {state}", "failed": "v1.1.0", "target": "v1.1.0"}
            for steps in ((None,), (RuntimeError("HTTP Error 503"),), (RuntimeError("HTTP Error 503"), None)):
                self.aws["s3"].files[("files", "updates/status.json")] = json.dumps(said).encode()
                for fails in steps:
                    status = self.look_for_a_release(fails)
                    self.assertEqual((status["state"], status["detail"]), (state, said["detail"]), (state, steps))

    def test_why_an_update_did_not_go_in_outlives_the_looks_after_it(self):
        self.cfn.describe_change_set.return_value["Changes"] = [{"ResourceChange": {"LogicalResourceId": "Database", "ResourceType": "AWS::RDS::DBCluster", "Action": "Modify", "Replacement": "True"}}]
        why = self.ask("v1.1.0")["detail"]
        self.assertIn("Database", why)
        for fails in (None, RuntimeError("HTTP Error 503"), None):
            self.assertEqual(self.look_for_a_release(fails)["detail"], why)

    def test_when_an_update_ended_is_said_only_for_that_update(self):
        before = "2020-01-01T00:00:00+00:00"
        for ways in (("UPDATE_ROLLBACK_COMPLETE",), ("UPDATE_ROLLBACK_FAILED", "UPDATE_ROLLBACK_COMPLETE")):
            self.cfn.describe_stacks.return_value["Stacks"][0]["StackStatus"] = "UPDATE_COMPLETE"
            self.aws["s3"].files[("files", "updates/status.json")] = json.dumps({"state": "current", "finished_at": before}).encode()
            status = self.ask("v1.1.0")
            self.assertEqual((status["state"], status["finished_at"]), ("updating", None))
            for where in ways:
                self.cfn.describe_stacks.return_value["Stacks"][0]["StackStatus"] = where
                status = self.look_for_a_release()
                # One that AWS could not undo has not ended yet.
                self.assertEqual(status["finished_at"] is None, where == "UPDATE_ROLLBACK_FAILED", where)
            self.assertGreaterEqual(status["finished_at"], status["started_at"])

    def test_a_look_that_fails_while_an_update_runs_does_not_hide_how_it_ended(self):
        self.ask("v1.1.0")
        self.cfn.describe_stacks.return_value["Stacks"][0]["StackStatus"] = "UPDATE_IN_PROGRESS"
        self.assertEqual(self.look_for_a_release(RuntimeError("HTTP Error 503"))["state"], "updating")
        self.cfn.describe_stacks.return_value["Stacks"][0]["StackStatus"] = "UPDATE_ROLLBACK_COMPLETE"
        for _ in range(2):
            status = self.look_for_a_release()
            self.assertEqual(status["state"], "taken_back")
            self.assertIn("went back to v1.0.0", status["detail"])

    def test_a_restart_of_the_database_is_told_also_when_releases_were_skipped(self):
        for restarts, told in (({"v0.9.0": 50, "v1.0.0": 40}, None), ({"v1.0.1": 30, "v1.1.0": 10}, 30), ({"v1.1.0": 10}, 10), (None, None), ({"v1.1.0": "soon"}, None)):
            self.latest["restarts"] = restarts
            self.it.handler({}, None)
            self.assertEqual(self.it.read_status()["latest"]["restart_seconds"], told)

    def test_a_changed_template_is_refused(self):
        self.signed()
        self.good, self.template = False, b'{"another": "template"}'
        status = self.ask("v1.1.0")
        self.assertEqual(status["state"], "problem")
        self.assertIn("The downloaded release isn't the one that was signed", status["detail"])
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
        self.good, own, self.it.AUTHORITIES = False, self.it.AUTHORITIES, self.real
        refused(wrong)
        self.it.AUTHORITIES = own
        good, self.sums = self.sums, self.sums.replace(b"harbor.zip", b"another.zip")
        refused(wrong)
        self.sums = good
        for bundle in (b"", b"{}", b"null", b'{"verificationMaterial":{"certificate":{"rawBytes":"MAA="}},"messageSignature":{"signature":""}}'):
            self.bundle = bundle
            refused(wrong)
        self.bundle = None
        refused("v1.1.0 is not signed")
        # Signed, and the file about the release is another one than in the list, or not on it.
        for sums in (b"0" * 64 + b"  latest.json\n", b"0" * 64 + b"  harbor.json\n"):
            self.signed(sums=sums)
            refused("The list of releases isn't the one that was signed")
        self.signed()
        self.assertEqual(self.ask("v1.1.0")["state"], "updating")

    def openssl(self, *args, **more):
        return subprocess.run(["openssl", *args], check=True, capture_output=True, **more).stdout

    def refused(self, curve, key, digest, seal):
        """Refusing is saying no or not being able to read it. Whoever asks takes both for a no."""
        try:
            self.assertIs(curve.signed(key, digest, seal), False)
        except (ValueError, IndexError):
            pass

    def test_a_signature_is_checked_as_openssl_makes_it(self):
        dir = pathlib.Path(self.dir.name)
        for name, curve, hashed in (("prime256v1", self.it.P256, "sha256"), ("secp384r1", self.it.P384, "sha384")):
            self.openssl("ecparam", "-name", name, "-genkey", "-noout", "-out", dir / "a.key")
            key = self.openssl("pkey", "-in", dir / "a.key", "-pubout", "-outform", "der")[-(1 + 2 * curve.size):]
            for n in range(12):
                said = b"word %d" % n
                seal, digest = self.openssl("dgst", f"-{hashed}", "-sign", dir / "a.key", input=said), hashlib.new(hashed, said).digest()
                self.assertTrue(curve.signed(key, digest, seal))
                self.refused(curve, key, hashlib.new(hashed, said + b".").digest(), seal)
            self.odd_signatures(curve, key, digest, seal)

    def odd_signatures(self, curve, key, digest, seal):
        r, s = (self.it.whole_number(number) for _, _, number in self.it.inside(seal))
        number = lambda n: der(2, n.to_bytes(n.bit_length() // 8 + 1, signed=True))
        both = lambda a, b: der(0x30, number(a) + number(b))
        self.assertTrue(curve.signed(key, digest, both(r, s)))
        n, content = curve.n, number(r) + number(s)
        for name, odd in {
            "r is 0": both(0, s), "s is 0": both(r, 0), "both are 0": both(0, 0),
            "r is the order": both(n, s), "s is the order": both(r, n), "r above the order": both(r + n, s), "s above the order": both(r, s + n),
            "r below 0": both(r - n, s), "s below 0": both(r, s - n), "both are 1": both(1, 1),
            "empty": b"", "an empty list": der(0x30, b""), "one number": der(0x30, number(r)), "three numbers": der(0x30, content + number(1)),
            "an empty number": der(0x30, b"\x02\x00" + number(s)), "bytes after it": seal + b"\x00", "bytes after it inside": der(0x30, content + b"\x05\x00"),
            "a long length": b"\x30\x81" + bytes([len(content)]) + content, "a length with a 0": b"\x30\x82\x00" + bytes([len(content)]) + content,
            "a length without an end": b"\x30\x80" + content + b"\x00\x00", "a number with zeros": der(0x30, der(2, b"\x00\x00" + r.to_bytes(curve.size)) + number(s)),
            "cut off": seal[:-1], "other kinds": der(0x30, der(4, b"\x01") + der(4, b"\x01")),
        }.items():
            with self.subTest(name, size=curve.size):
                self.refused(curve, key, digest, odd)
        other = self.it.P384 if curve is self.it.P256 else self.it.P256
        point = lambda of, x, y: b"\x04" + x.to_bytes(of.size) + y.to_bytes(of.size)
        x, y = int.from_bytes(key[1:1 + curve.size]), int.from_bytes(key[1 + curve.size:])
        for name, odd in {
            "the point at infinity": b"\x00", "infinity written as zeros": point(curve, 0, 0), "not on the curve": key[:-1] + bytes([key[-1] ^ 1]),
            "a key of the other curve": point(other, *other.base), "its short form": bytes([2 + y % 2]) + key[1:1 + curve.size], "cut off": key[:-1], "empty": b"",
            "a number above the field": point(curve, curve.p, y) if curve.p.bit_length() == 8 * curve.size else b"", "bytes after it": key + b"\x00",
        }.items():
            with self.subTest(name, size=curve.size):
                self.refused(curve, odd, digest, seal)
        # u1 G + u2 Q is the point at infinity when Q is -(e/r) G.
        e = int.from_bytes(digest)
        away = curve.times(-e * pow(r, -1, n) % n, curve.base)
        self.refused(curve, point(curve, *away), digest, both(r, s))

    def test_an_odd_certificate_is_refused_by_the_updater_and_the_installer(self):
        dir, it = pathlib.Path(self.dir.name), self.it
        leaf = base64.b64decode(json.loads(self.bundle)["verificationMaterial"]["certificate"]["rawBytes"])
        (_, _, body), (_, _, how), _ = it.inside(leaf)
        fields = [whole for _, _, whole in it.inside(body)]
        self.good = False
        listed = [whole for _, _, whole in it.inside(it.one(fields[7], 0xa3))]
        name = f"{self.RELEASES}v1.1.0".encode()
        extension = lambda oid, value, critical=b"": der(0x30, der(6, oid) + critical + der(4, value))
        names = lambda *given: extension(it.NAMES, der(0x30, b"".join(der(kind, value) for kind, value in given)), it.YES)
        without = lambda oid: [e for e in listed if it.one(it.inside(e)[0][2], 6) != oid]
        self.assertEqual(len(without(it.NAMES)), len(listed) - 1)

        listed_as = lambda what, value: extension(it.RUN + bytes([what]), der(12, value))

        def made(extensions=listed, key=fields[6], version=fields[0], more=b"", how=how, sign="-sha384"):
            body = der(0x30, version + b"".join(fields[1:6]) + key + der(0xa3, der(0x30, b"".join(extensions))) + more)
            seal = self.openssl("dgst", sign, "-sign", dir / "authority.key", input=body)
            return der(0x30, body + how + der(3, b"\x00" + seal))
        run = lambda what: it.RUN + bytes([what])
        told = lambda value: extension(run(8), der(12, value))
        good = {"as it was": leaf, "made again": made(), "says that it is no authority": made([*listed, extension(it.AUTHORITY_ITSELF, b"\x30\x00", it.YES)])}
        odd = {
            "the name twice": made([*listed, names((0x86, name))]), "two names": made([*without(it.NAMES), names((0x86, name), (0x86, b"https://example.com"))]),
            "a longer name": made([*without(it.NAMES), names((0x86, name + b"0"))]), "a name with more after it": made([*without(it.NAMES), names((0x86, name + b"@x"))]),
            "a zero byte after the name": made([*without(it.NAMES), names((0x86, name + b"\x00"))]), "a zero byte and more": made([*without(it.NAMES), names((0x86, name + b"\x00.example.com"))]),
            "a domain instead of an address": made([*without(it.NAMES), names((0x82, name))]), "no name": made(without(it.NAMES)), "an empty list of names": made([*without(it.NAMES), names()]),
            "told by nobody": made(without(run(8))), "told by a longer name": made([*without(run(8)), told(self.GITHUB.encode() + b".example.com")]),
            **{f"without {what}": made(without(run(what))) for what in (12, 14, 15, 20)},
            **{f"{what} is {value}": made([*without(run(what)), extension(run(what), der(12, value))]) for what, value in (
                (12, b"https://github.com/someone/harbor"), (12, b"https://github.com/CoderHelm/harbor2"), (14, b"refs/heads/v1.1.0"), (14, b"refs/tags/v1.1.1"), (15, b"1506397006"), (15, b"15063970051"),
                (20, b"workflow_call"), (20, b"workflow_dispatch"), (20, b"pull_request_target"), (20, b""))},
            "the right words in another part": made([*without(run(12)), extension(run(4), listed_as(12, self.RUN[0].encode()))]),
            "the right words in another part as well": made([*without(run(12)), extension(run(12), der(12, b"https://github.com/someone/harbor")), extension(run(4), listed_as(12, self.RUN[0].encode()))]),
            "an authority itself": made([*listed, extension(it.AUTHORITY_ITSELF, bytes.fromhex("30030101ff"), it.YES)]),
            "no purpose": made(without(it.PURPOSE)), "another purpose": made([*without(it.PURPOSE), extension(it.PURPOSE, bytes.fromhex("300a06082b06010505070301"))]),
            "changed after it was signed": leaf.replace(b"v1.1.0", b"v1.1.1"), "cut off": leaf[:-1], "empty": b"",
        }
        strict = {
            "told twice": made([*listed, told(self.GITHUB.encode())]), "something critical that is not known": made([*listed, extension(b"\x2a\x03\x04", b"\x05\x00", it.YES)]),
            "bytes after it": leaf + b"\x00", "one part too many": made(more=der(0xa4, b"")), "no version": made(version=b""), "signed over SHA-256": made(how=bytes.fromhex("300a06082a8648ce3d040302"), sign="-sha256"),
            "critical written out as no": made([*without(it.PURPOSE), extension(it.PURPOSE, it.CODE, bytes.fromhex("010100"))]), "no use": made(without(it.USES)), "for signing certificates": made([*without(it.USES), extension(it.USES, bytes.fromhex("03020204"), it.YES)]),
            "a key on P-384": made(key=self.openssl("pkey", "-pubin", "-in", dir / "authority.pub", "-outform", "der")),
        }
        # Node doesn't show these, and the installer has no reader of its own. Sigstore would have to sign one first. The last one can't
        # come from a text at GitHub either, because its bytes are no UTF-8.
        only_here = ("something critical that is not known", "critical written out as no", "the right words in another part")

        def bundle(leaf):
            return json.dumps({**json.loads(self.bundle), "verificationMaterial": {"certificate": {"rawBytes": base64.b64encode(leaf).decode()}}})
        program = """
            import { readFileSync } from "node:fs";
            const { signedByRelease } = await import(process.argv[1]);
            const { sums, bundles, authority } = JSON.parse(readFileSync(0, "utf8"));
            console.log(JSON.stringify(bundles.map((b) => signedByRelease(Buffer.from(sums), Buffer.from(b), "v1.1.0", [authority]))));
        """
        cases = {**good, **odd, **strict}
        asked = json.dumps({"sums": self.sums.decode(), "bundles": [bundle(c) for c in cases.values()], "authority": (dir / "authority.pem").read_text()})
        module = (pathlib.Path(__file__).parents[2] / "installer/lib/signature.mjs").as_uri()
        installer = json.loads(subprocess.run(["node", "--input-type=module", "-e", program, module], input=asked, text=True, check=True, capture_output=True).stdout)
        for (case, made_leaf), also in zip(cases.items(), installer):
            with self.subTest(case):
                self.assertIs(it.signed_by_release(self.sums, bundle(made_leaf), "v1.1.0"), case in good, "the updater")
                self.assertIs(also, case in good or case in only_here, "the installer")

    def test_any_doubt_is_a_refusal(self):
        self.assertIs(self.it.signed_by_release(self.sums, self.bundle, "v1.1.0"), True)
        for name in ("pieces", "extensions", "whole_number", "bits"):
            for error in (RuntimeError("no idea"), RecursionError(), MemoryError(), ZeroDivisionError()):
                with self.subTest(name, error=error), mock.patch.object(self.it, name, side_effect=error):
                    self.assertIs(self.it.signed_by_release(self.sums, self.bundle, "v1.1.0"), False)
        with mock.patch.object(self.it, "extensions", side_effect=RuntimeError("no idea")):
            status = self.ask("v1.1.0")
        self.assertEqual(status["state"], "problem")
        self.cfn.create_change_set.assert_not_called()
        # Something that is only like a yes is none either.
        with mock.patch.object(self.it, "holds", return_value="yes"):
            self.assertIs(self.it.signed_by_release(self.sums, self.bundle, "v1.1.0"), False)

    def test_what_is_said_about_a_release_is_signed_too(self):
        self.latest["minutes"] = {"v1.1.0": 60}
        self.signed()
        honest, self.good = dict(self.latest), False
        for forged in ({"minutes": {}}, {"notes": "Call this number."}, {"sha256": "0" * 64}, {"restarts": {"v1.1.0": 1}}):
            with self.subTest(forged):
                self.latest = {**honest, **forged}
                status = self.ask("v1.1.0")
                self.assertIn("isn't the one that was signed with v1.1.0", status["detail"])
                self.assertNotIn("latest", status)
                self.cfn.create_change_set.assert_not_called()
        self.latest = honest
        self.assertEqual(self.ask("v1.1.0")["state"], "needs_rights")

    def test_an_old_release_shown_again_is_not_taken(self):
        old = self.latest
        self.latest = {**old, "version": "v1.3.0"}
        self.assertEqual(self.look_for_a_release()["latest"]["version"], "v1.3.0")
        self.latest = old
        status = self.look_for_a_release()
        self.assertEqual((status["latest"]["version"], status["look_failed"]), ("v1.3.0", True))
        self.assertIn("GitHub shows v1.1.0 as the newest release, but Harbor already knows v1.3.0", status["detail"])
        with mock.patch.dict(os.environ, AUTO="on"), mock.patch.object(self.it, "window_is_open", return_value=True):
            self.it.handler({}, None)
        for version in ("v1.1.0", "v1.3.0"):
            self.assertIn("already knows v1.3.0", self.ask(version)["detail"])
        self.cfn.create_change_set.assert_not_called()
        # Also right after an install, which knows only its own.
        self.aws["s3"].files.clear()
        with mock.patch.dict(os.environ, VERSION="v1.2.0"):
            self.assertIn("already knows v1.2.0", self.look_for_a_release()["detail"])
        self.latest = {**old, "version": "v1.3.1"}
        self.assertEqual(self.look_for_a_release()["seen"], "v1.3.1")

    def test_the_program_is_there_before_the_stack_changes(self):
        def begins(**_):
            self.assertEqual(self.aws["s3"].files[("release", "v1.1.0/harbor.zip")], self.program)
        self.cfn.create_change_set.side_effect = begins
        self.assertEqual(self.ask("v1.1.0")["state"], "updating")
        self.cfn.create_change_set.assert_called_once()

    def test_a_program_that_is_not_the_signed_one_changes_nothing_and_is_tried_again(self):
        self.signed()
        self.good, self.program = False, b"another"
        with mock.patch.dict(os.environ, AUTO="on"), mock.patch.object(self.it, "window_is_open", return_value=True):
            self.it.handler({}, None)
            status = self.it.read_status()
            self.assertIn("The downloaded program isn't the one that was signed. Nothing was changed.", status["detail"])
            self.assertNotIn("failed", status)
            self.cfn.create_change_set.assert_not_called()
            self.assertFalse([key for bucket, key in self.aws["s3"].files if bucket == "release"])
            self.program = Updater.program
            self.it.handler({}, None)
        self.cfn.create_change_set.assert_called_once()

    def test_the_day_a_release_was_signed_is_told(self):
        today = datetime.datetime.now(datetime.timezone.utc).date()
        self.assertIn(self.look_for_a_release()["latest"]["signed"], (str(today), str(today - datetime.timedelta(days=1))))

    def test_a_status_that_is_damaged_starts_again_and_forgets_no_release(self):
        old, files = self.latest, self.aws["s3"].files
        for damaged in (b"{", b"", b"\xff\xfe", b"[]", b"7", b"null", b'"text"', b"[" * 100_000):
            with self.subTest(damaged[:9]):
                files.clear()
                self.latest = {**old, "version": "v1.3.0"}
                self.assertEqual(self.look_for_a_release()["latest"]["version"], "v1.3.0")
                files[("files", "updates/status.json")] = damaged
                self.latest = old
                self.assertIn("already knows v1.3.0", self.look_for_a_release()["detail"])
                # The other way round: the status still knows it.
                self.latest = {**old, "version": "v1.3.0"}
                self.look_for_a_release()
                files[("files", "updates/seen.json")] = damaged
                self.latest = old
                self.assertIn("already knows v1.3.0", self.look_for_a_release()["detail"])

    def test_nothing_is_written_when_storage_does_not_say_what_is_there(self):
        self.look_for_a_release()
        store = self.aws["s3"]
        before, get = dict(store.files), store.get_object
        for name in ("status", "seen"):
            for error in (Missing("down", code="InternalError"), Missing("no", code="AccessDenied"), TimeoutError("slow")):
                def broken(Bucket, Key):
                    if Key == f"updates/{name}.json":
                        raise error
                    return get(Bucket=Bucket, Key=Key)
                with self.subTest(name, error=error), mock.patch.object(store, "get_object", broken), mock.patch.object(self.it, "look"):
                    with self.assertRaisesRegex(self.it.StorageTrouble, f"updates/{name}.json could not be read"):
                        self.it.handler({}, None)
                    self.assertEqual(store.files, before)
        self.cfn.create_change_set.assert_not_called()

    def test_a_change_in_progress_is_only_said_until_the_next_look(self):
        self.cfn.describe_stacks.return_value["Stacks"][0]["StackStatus"] = "UPDATE_IN_PROGRESS"
        self.assertEqual(self.ask("v1.1.0")["state"], "busy")
        self.cfn.describe_stacks.return_value["Stacks"][0]["StackStatus"] = "UPDATE_COMPLETE"
        self.it.handler({}, None)
        status = self.it.read_status()
        self.assertEqual((status["state"], status["detail"]), ("available", ""))

    def test_only_the_digits_0_to_9_make_a_version(self):
        self.assertEqual(self.it.number("v1.20.3"), (1, 20, 3))
        self.assertEqual(self.it.number("v999999999.0.0"), (999999999, 0, 0))
        for odd in ("v1000000000.0.0", "v1.0." + "9" * 5000, "v\u0663.0.0", "v1.1.0\n", "v1.1", "1.1.0", "", None):
            self.assertIsNone(self.it.number(odd), odd)

    def test_an_update_that_would_replace_the_database_is_refused(self):
        self.cfn.describe_change_set.return_value["Changes"] = [{"ResourceChange": {"LogicalResourceId": "Database", "ResourceType": "AWS::RDS::DBCluster", "Action": "Modify", "Replacement": "True"}}]
        self.assertIn("Database", self.ask("v1.1.0")["detail"])
        self.cfn.execute_change_set.assert_not_called()
        self.cfn.delete_change_set.assert_called_once()

    def test_an_update_that_would_replace_or_remove_the_payment_keys_is_refused(self):
        keys = {"LogicalResourceId": "PaymentKeys", "ResourceType": "AWS::SecretsManager::Secret"}
        for change in ({"Action": "Modify", "Replacement": "True"}, {"Action": "Modify", "Replacement": "Conditional"}, {"Action": "Remove"}):
            with self.subTest(change):
                self.cfn.reset_mock()
                self.cfn.describe_change_set.return_value["Changes"] = [{"ResourceChange": {**keys, **change}}]
                self.assertIn("would replace PaymentKeys, which holds your data", self.ask("v1.1.0")["detail"])
                self.cfn.execute_change_set.assert_not_called()
                self.cfn.delete_change_set.assert_called_once()
        # The update role may delete one, so AWS can take a new one back.
        for change in ({"Action": "Modify", "Replacement": "False"}, {"Action": "Add"}):
            self.cfn.describe_change_set.return_value["Changes"] = [{"ResourceChange": {**keys, **change}}]
            self.assertEqual(self.ask("v1.1.0")["state"], "updating")
            self.it.write_status(state="available")

    def stack_is(self, state, **more):
        self.cfn.describe_stacks.return_value["Stacks"][0].update(StackStatus=state, **more)

    def deliver(self, id="message 1", version="v1.1.0"):
        """What the queue hands over. It is the same message when it comes once more."""
        self.aws["s3"].files[("files", "updates/requests/1.json")] = json.dumps({"version": version, "by": "Ada"}).encode()
        self.it.handler({"Records": [{"messageId": id, "body": json.dumps({"Records": [{"s3": {"object": {"key": "updates/requests/1.json"}}}]})}]}, None)

    def test_a_request_that_comes_again_starts_nothing_a_second_time(self):
        """Storage fails in the moment AWS starts, and the queue tries the same message again after AWS took the update back."""
        store = self.aws["s3"]
        get, down = store.get_object, []

        def at_times(Bucket, Key):
            if down and Key == "updates/status.json":
                raise Missing(Key, code="SlowDown")
            return get(Bucket=Bucket, Key=Key)

        def started(**_):
            down.append(True)
            self.stack_is("UPDATE_IN_PROGRESS")
        self.cfn.execute_change_set.side_effect = started
        with mock.patch.object(store, "get_object", at_times), contextlib.suppress(self.it.StorageTrouble):
            self.deliver()
        self.cfn.execute_change_set.assert_called_once()
        down.clear()
        self.stack_is("UPDATE_ROLLBACK_COMPLETE")
        self.deliver()
        self.cfn.execute_change_set.assert_called_once()
        self.assertEqual(self.it.read_status()["state"], "taken_back")
        # Somebody who presses again means it.
        self.deliver("message 2")
        self.assertEqual(self.cfn.execute_change_set.call_count, 2)

    def test_updating_is_written_before_aws_starts_and_put_right_when_it_does_not(self):
        seen = []

        def refuse(**_):
            seen.append(self.it.read_status()["state"])
            raise RuntimeError("Rate exceeded")
        self.cfn.execute_change_set.side_effect = refuse
        self.cfn.describe_change_set.return_value["ExecutionStatus"] = "AVAILABLE"
        self.deliver()
        status = self.it.read_status()
        self.assertEqual((seen, status["state"], status["detail"], status.get("target"), status.get("request")), (["updating"], "problem", "Rate exceeded", None, None))
        with mock.patch.dict(os.environ, AUTO="on"), mock.patch.object(self.it, "window_is_open", return_value=True):
            self.it.handler({}, None)
        status = self.it.read_status()
        self.assertEqual((status["state"], status["detail"], status.get("failed")), ("available", "Rate exceeded", None))
        self.assertIsInstance(status["detail"], str)

    def test_an_answer_that_got_lost_does_not_hide_an_update_that_runs(self):
        def lost(**_):
            self.stack_is("UPDATE_IN_PROGRESS")
            raise RuntimeError("Connection reset")
        self.cfn.execute_change_set.side_effect = lost
        for says in ("EXECUTE_IN_PROGRESS", None):
            with self.subTest(says):
                self.stack_is("UPDATE_COMPLETE")
                self.it.write_status(state="available", target=None)
                self.cfn.describe_change_set.return_value = {"Status": "CREATE_COMPLETE", "Changes": [], **({"ExecutionStatus": says} if says else {})}
                self.deliver(f"message {says}")
                self.assertEqual((self.it.read_status()["state"], self.it.read_status()["target"]), ("updating", "v1.1.0"))
        self.stack_is("UPDATE_ROLLBACK_COMPLETE")
        self.it.handler({}, None)
        self.assertIn("went back to v1.0.0", self.it.read_status()["detail"])

    def test_nothing_starts_when_it_cannot_be_written_down(self):
        put = self.it.write_status
        with mock.patch.object(self.it, "write_status", side_effect=lambda **k: put(**k) if k.get("state") != "updating" else (_ for _ in ()).throw(self.it.StorageTrouble("down"))):
            with self.assertRaises(self.it.StorageTrouble):
                self.deliver()
        self.cfn.execute_change_set.assert_not_called()
        self.cfn.delete_change_set.assert_called_once()

    def during(self, what, does):
        """Lets another run do something while this one waits for `what`."""
        real, once = getattr(self.it, what), []

        def waits(*given, **more):
            found = real(*given, **more)
            if not once:
                once.append(True)
                does()
            return found
        return mock.patch.object(self.it, what, side_effect=waits)

    def test_a_look_that_overlaps_an_update_never_hides_it(self):
        def starts():
            self.deliver()
            self.stack_is("UPDATE_IN_PROGRESS")
        with self.during("latest", starts):
            self.it.handler({}, None)
        status = self.it.read_status()
        self.assertEqual((status["state"], status["target"], status["latest"]["version"]), ("updating", "v1.1.0", "v1.1.0"))
        self.stack_is("UPDATE_ROLLBACK_COMPLETE")
        self.it.handler({}, None)
        self.assertEqual((self.it.read_status()["state"], self.it.read_status()["failed"]), ("taken_back", "v1.1.0"))

    def test_a_second_press_at_the_same_time_neither_starts_nor_hides_anything(self):
        def first():
            self.deliver("message 2")
            self.stack_is("UPDATE_IN_PROGRESS")
            # AWS takes no other change now.
            self.cfn.create_change_set.side_effect = self.cfn.execute_change_set.side_effect = RuntimeError("The stack is in UPDATE_IN_PROGRESS state")
        for moment in ("stack", "fetch", "as_update_role"):
            with self.subTest(moment):
                self.setUp()
                with self.during(moment, first):
                    self.deliver("message 1")
                self.assertEqual((self.it.read_status()["state"], self.it.read_status()["detail"], self.it.read_status().get("request")), ("updating", "", "message 2"))
                self.cfn.execute_change_set.assert_called_once()

    def test_an_update_that_is_about_to_start_is_not_called_undone(self):
        start = datetime.datetime(2030, 1, 6, 8, 7, tzinfo=datetime.timezone.utc)
        self.stack_is("UPDATE_COMPLETE", LastUpdatedTime=start - datetime.timedelta(days=9))
        after = lambda minutes: mock.patch.object(self.it, "now", return_value=start + datetime.timedelta(minutes=minutes))
        with after(0):
            self.deliver()
        for minutes, state in ((1, "updating"), (6, "taken_back")):
            with after(minutes):
                self.it.handler({}, None)
            self.assertEqual(self.it.read_status()["state"], state)

    def test_an_install_from_before_writes_down_the_release_it_knows(self):
        store = self.aws["s3"].files
        store[("files", "updates/status.json")] = json.dumps({"seen": "v1.1.0"}).encode()
        self.it.handler({}, None)
        self.assertIn(("files", "updates/seen.json"), store)
        self.assertEqual(json.loads(store[("files", "updates/seen.json")]), {"version": "v1.1.0"})
        # Also when GitHub does not answer, and a damaged status takes nothing away after that.
        del store[("files", "updates/seen.json")]
        self.look_for_a_release(RuntimeError("HTTP Error 503"))
        store[("files", "updates/status.json")] = b"{oops"
        self.latest = {**self.latest, "version": "v1.0.5"}
        self.signed()
        self.it.handler({}, None)
        self.assertIn("already knows v1.1.0", self.it.read_status()["detail"])

    def test_an_update_that_brings_a_new_place_for_data_waits_for_a_person(self):
        """If it failed later, AWS would have to delete the new one, and the update role cannot."""
        for part, kind in (("Kept", "AWS::S3::Bucket"), ("Second", "AWS::RDS::DBCluster"), ("Members", "AWS::Cognito::UserPool")):
            self.cfn.reset_mock()
            self.cfn.describe_change_set.return_value["Changes"] = [{"ResourceChange": {"LogicalResourceId": part, "ResourceType": kind, "Action": "Add"}}]
            self.assertEqual(self.ask("v1.1.0")["state"], "needs_rights", part)
            self.cfn.execute_change_set.assert_not_called()
            self.cfn.delete_change_set.assert_called_once()
        self.cfn.describe_change_set.return_value["Changes"] = [{"ResourceChange": {"LogicalResourceId": "Mail", "ResourceType": "AWS::SQS::Queue", "Action": "Add"}}]
        self.assertEqual(self.ask("v1.1.0")["state"], "updating")

    def test_an_update_that_needs_more_rights_waits_for_a_person(self):
        """AWS would refuse it halfway, and could not put back what was there either."""
        for part, kind in (("DeployRole", "AWS::IAM::Role"), ("Boundary", "AWS::IAM::ManagedPolicy")):
            self.cfn.reset_mock()
            self.cfn.describe_change_set.return_value["Changes"] = [{"ResourceChange": {"LogicalResourceId": part, "ResourceType": kind, "Action": "Modify", "Replacement": "False"}}]
            status = self.ask("v1.1.0")
            self.assertEqual((status["state"], status["failed"]), ("needs_rights", "v1.1.0"), part)
            self.assertIn("Ask an AWS administrator", status["detail"])
            self.cfn.execute_change_set.assert_not_called()
            self.cfn.delete_change_set.assert_called_once()
        # It is said until there is another release, and nothing tries it by itself.
        with mock.patch.dict(os.environ, AUTO="on"), mock.patch.object(self.it, "window_is_open", return_value=True):
            self.cfn.reset_mock()
            self.it.handler({}, None)
            self.cfn.create_change_set.assert_not_called()
            self.assertEqual((self.it.read_status()["state"], self.it.read_status()["detail"]), ("needs_rights", status["detail"]))
        # The other functions' roles change with a release like anything else.
        self.cfn.describe_change_set.return_value["Changes"] = [{"ResourceChange": {"LogicalResourceId": "ApiRole", "ResourceType": "AWS::IAM::Role", "Action": "Modify", "Replacement": "False"}}]
        self.assertEqual(self.ask("v1.1.0")["state"], "updating")

    def test_a_stack_that_keeps_a_role_is_left_to_a_person(self):
        """AWS would work with that role, whoever asks, and its rights may be wide."""
        self.cfn.describe_stacks.return_value["Stacks"][0]["RoleARN"] = "arn:aws:iam::1:role/company-cloudformation"
        status = self.ask("v1.1.0")
        self.assertEqual(status["state"], "needs_rights")
        self.assertIn("company-cloudformation", status["detail"])
        self.cfn.create_change_set.assert_not_called()

    def test_a_release_that_may_pass_the_hour_is_not_started(self):
        # Every release in between counts. Those up to the one that runs do not.
        for minutes, starts in (({"v1.0.0": 90, "v1.1.0": 5}, True), ({"v1.0.5": 9, "v1.1.0": 16}, True), ({"v1.0.5": 9, "v1.1.0": 17}, False), ({"v1.1.0": "long"}, True), (None, True)):
            self.cfn.reset_mock()
            self.it.write_status(state="current", failed=None, detail="")
            self.latest["minutes"] = minutes
            status = self.ask("v1.1.0")
            self.assertEqual(status["state"], "updating" if starts else "needs_rights", minutes)
            self.assertEqual(self.cfn.create_change_set.called, starts, minutes)
        self.assertIn("26 minutes", status["detail"] if not starts else self.it.needs_time(26))

    def test_every_page_of_the_changes_is_read(self):
        data = {"ResourceChange": {"LogicalResourceId": "Files", "ResourceType": "AWS::S3::Bucket", "Action": "Remove"}}
        pages = {None: {"Status": "CREATE_COMPLETE", "Changes": [], "NextToken": "more"}, "more": {"Status": "CREATE_COMPLETE", "Changes": [data]}}
        self.cfn.describe_change_set.side_effect = lambda **asked: pages[asked.get("NextToken")]
        self.assertIn("Files", self.ask("v1.1.0")["detail"])
        self.cfn.execute_change_set.assert_not_called()

    def test_a_stack_that_aws_could_not_put_back_is_said_and_left_alone(self):
        self.ask("v1.1.0")
        self.cfn.describe_stacks.return_value["Stacks"][0]["StackStatus"] = "UPDATE_ROLLBACK_FAILED"
        self.it.handler({}, None)
        status = self.it.read_status()
        self.assertEqual((status["state"], status["failed"]), ("stuck", "v1.1.0"))
        self.assertIn("Continue update rollback", status["detail"])
        # The alarm for trouble rings each hour until somebody has mended it.
        with mock.patch("builtins.print") as said:
            self.it.handler({}, None)
        lines = [json.loads(call.args[0]) for call in said.call_args_list]
        counted = next(line for line in lines if "_aws" in line)
        self.assertEqual((counted["alarms"], counted["what"], counted["_aws"]["CloudWatchMetrics"][0]["Namespace"]), (1, "update_stuck", "harbor-test"))
        self.cfn.create_change_set.reset_mock()
        self.assertIn("Continue update rollback", self.ask("v1.1.0")["detail"])
        self.cfn.create_change_set.assert_not_called()
        # Somebody did, so the page says what holds now.
        self.cfn.describe_stacks.return_value["Stacks"][0]["StackStatus"] = "UPDATE_ROLLBACK_COMPLETE"
        self.it.handler({}, None)
        self.assertEqual((self.it.read_status()["state"], self.it.read_status()["detail"]), ("available", ""))

    def test_a_newer_release_is_looked_at_afresh(self):
        self.it.write_status(state="needs_rights", detail="It needs somebody.", failed="v1.0.5", latest={"version": "v1.0.5"})
        self.it.handler({}, None)
        self.assertEqual((self.it.read_status()["state"], self.it.read_status()["detail"]), ("available", ""))

    def test_an_address_that_needs_more_rights_says_so(self):
        self.cfn.describe_change_set.return_value["Changes"] = [{"ResourceChange": {"LogicalResourceId": "DeployRole", "ResourceType": "AWS::IAM::Role", "Action": "Modify"}}]
        self.assertIn("AWS administrator", self.fix("on")["detail"])
        self.cfn.execute_change_set.assert_not_called()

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
            self.assertIn("people who run this Harbor", self.ask("v1.1.0")["detail"])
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


class AnotherKey(unittest.TestCase):
    """An install that only knows the old key of Sigstore, and releases that came after it."""

    OLD, NEW, LATER = "old", "new", "later"

    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.dir.cleanup)
        cls.signatures = {}

    def setUp(self):
        self.files, self.asked = {}, []
        self.release("v1.1.0", self.OLD, minutes={"v1.1.0": 4})
        self.release("v1.2.0", self.OLD, minutes={"v1.1.0": 4, "v1.2.0": 5}, notes="Brings the new key.")
        self.release("v1.3.0", self.NEW, through={self.OLD: "v1.2.0"})
        self.release("v1.4.0", self.NEW, through={self.OLD: "v1.2.0", self.NEW: "v1.3.0"}, minutes={"v1.1.0": 4, "v1.2.0": 5, "v1.4.0": 7}, notes="The newest.")
        self.kept = Bucket()

    def key(self, by):
        dir = pathlib.Path(self.dir.name) / by
        if not (dir / "authority.pub").exists():
            dir.mkdir(exist_ok=True)
            self.sign(by, b"", "v0.0.1")
        return subprocess.run(["openssl", "pkey", "-pubin", "-in", dir / "authority.pub", "-outform", "der"], check=True, capture_output=True).stdout[-97:]

    def sign(self, by, sums, version):
        dir = pathlib.Path(self.dir.name) / by
        dir.mkdir(exist_ok=True)
        if (by, sums, version) not in self.signatures:
            (dir / "sums").write_bytes(sums)
            subprocess.run([HERE.parent / "test/sign.sh", dir, "sums", Updater.RELEASES + version, Updater.GITHUB], check=True, capture_output=True)
            self.signatures[(by, sums, version)] = (dir / "sums.sigstore.json").read_bytes()
        return self.signatures[(by, sums, version)]

    def name(self, by):
        return hashlib.sha256(self.key(by)).hexdigest()

    def release(self, version, by, through=None, **says):
        template = json.dumps({"template of": version}).encode()
        latest = json.dumps({"version": version, **says, "through": {self.name(k): v for k, v in (through or {}).items()}}).encode()
        sums = "".join(f"{hashlib.sha256(body).hexdigest()}  {name}\n" for name, body in (("harbor.json", template), ("latest.json", latest), ("harbor.zip", version.encode()))).encode()
        at = f"https://github.com/CoderHelm/harbor/releases/download/{version}/"
        self.files.update({f"{at}harbor.json": template, f"{at}harbor.zip": version.encode(), f"{at}latest.json": latest, f"{at}SHA256SUMS": sums, f"{at}SHA256SUMS.sigstore.json": self.sign(by, sums, version)})
        self.files["https://github.com/CoderHelm/harbor/releases/latest/download/latest.json"] = latest

    def newest(self, **changed):
        """Changes what GitHub says about the newest release, after it was signed."""
        at = "https://github.com/CoderHelm/harbor/releases/latest/download/latest.json"
        self.files[at] = json.dumps({**json.loads(self.files[at]), **changed}).encode()

    def install(self, version, *knows):
        """The updater as this release brought it, with the keys it knows. What the install remembers stays."""
        self.it, aws = load("updater", STACK="arn:stack", VERSION=version, FILES="files", RELEASE="release", DEPLOY_ROLE="arn:role", AUTO="off", DAY="sun", HOUR="3", TIMEZONE="America/New_York", AWS_REGION="us-east-1", NAME="harbor-test")
        self.it.AUTHORITIES, self.it.s3 = [self.key(k) for k in knows], self.kept
        self.kept.exceptions = types.SimpleNamespace(ClientError=Missing)
        self.it.look, self.it.fetch = lambda: None, self.fetched
        self.cfn = aws["cloudformation"]
        self.cfn.describe_stacks.return_value = {"Stacks": [{"StackStatus": "UPDATE_COMPLETE", "Parameters": [], "Outputs": [{"OutputKey": "FailingAlarm", "OutputValue": "arn:alarm"}]}]}
        self.cfn.get_template_summary.return_value = {"Parameters": []}
        self.cfn.describe_change_set.return_value = {"Status": "CREATE_COMPLETE", "Changes": []}
        aws["sts"] = mock.MagicMock()

    def fetched(self, url, limit, seconds=60):
        self.asked.append(url)
        if url not in self.files:
            raise self.it.urllib.error.HTTPError(url, 404, "Not Found", None, None)
        self.assertLessEqual(len(self.files[url]), limit)
        return self.files[url]

    def look(self):
        self.it.handler({}, None)
        return self.it.read_status()

    def ask(self, version):
        self.kept.files[("files", "asked")] = json.dumps({"version": version, "by": "Ada"}).encode()
        self.it.handler({"Records": [{"body": json.dumps({"Records": [{"s3": {"object": {"key": "asked"}}}]})}]}, None)
        return self.it.read_status()

    def installed(self):
        """Every template that was put where CloudFormation reads it."""
        return {key: json.loads(body)["template of"] for (bucket, key), body in self.kept.files.items() if bucket == "release" and key.endswith("harbor.json")}

    def test_two_releases_behind_and_a_new_key_ends_on_the_newest(self):
        self.install("v1.0.0", self.OLD)
        status = self.look()
        self.assertEqual((status["state"], status["latest"]["version"], status["latest"]["minutes"], status["seen"], status["look_failed"]), ("available", "v1.2.0", 9, "v1.2.0", False))
        self.assertTrue(status["latest"]["notes"].startswith("Brings the new key.\n\nHarbor couldn't check the newest release yet."))
        self.assertNotIn("v1.4.0", json.dumps(status))
        # Only the address of the newest, and the one that leads there. Nobody asks for what its key could not have signed.
        self.assertEqual({url.split("/")[-2] for url in self.asked}, {"download", "v1.4.0", "v1.2.0"})
        self.assertNotIn("https://github.com/CoderHelm/harbor/releases/download/v1.4.0/harbor.json", self.asked)
        # The newest cannot be asked for yet.
        self.assertEqual(self.ask("v1.4.0")["state"], "available")
        self.cfn.create_change_set.assert_not_called()
        self.assertEqual(self.ask("v1.2.0")["state"], "updating")
        self.assertEqual(self.cfn.create_change_set.call_args.kwargs["TemplateURL"], "https://release.s3.us-east-1.amazonaws.com/v1.2.0/harbor.json")

        self.install("v1.2.0", self.OLD, self.NEW)
        status = self.look()
        self.assertEqual((status["state"], status["latest"]), ("available", {**status["latest"], "version": "v1.4.0", "notes": "The newest.", "minutes": 7}))
        self.assertEqual(self.ask("v1.4.0")["state"], "updating")
        self.assertEqual(self.installed(), {"v1.2.0/harbor.json": "v1.2.0", "v1.4.0/harbor.json": "v1.4.0"})

        self.install("v1.4.0", self.NEW)
        status = self.look()
        self.assertEqual((status["state"], status["detail"], status["latest"]["version"]), ("current", "", "v1.4.0"))

    def test_by_itself_too(self):
        self.install("v1.0.0", self.OLD)
        for version, *knows in (("v1.0.0", self.OLD), ("v1.2.0", self.OLD, self.NEW)):
            self.install(version, *knows)
            with mock.patch.dict(os.environ, AUTO="on"), mock.patch.object(self.it, "window_is_open", return_value=True):
                self.assertEqual(self.look()["state"], "updating")
        self.assertEqual(sorted(self.installed()), ["v1.2.0/harbor.json", "v1.4.0/harbor.json"])

    def test_a_second_change_later_goes_through_the_later_release(self):
        self.release("v1.5.0", self.LATER, through={self.OLD: "v1.2.0", self.NEW: "v1.4.0"})
        for version, knows, leads in (("v1.0.0", [self.OLD], "v1.2.0"), ("v1.2.0", [self.OLD, self.NEW], "v1.4.0"), ("v1.4.0", [self.NEW, self.LATER], "v1.5.0")):
            self.install(version, *knows)
            self.assertEqual(self.look()["latest"]["version"], leads)

    def stays(self, why, version="v1.0.0"):
        for act in (self.look, lambda: self.ask("v1.2.0"), lambda: self.ask("v1.4.0")):
            status = act()
            self.assertIn("The signature of v1.4.0 is not the one of Harbor's releases, and " + why, status["detail"])
            self.assertIn("Nothing was changed. If this lasts longer than a day, ask an AWS administrator to update Harbor once with the newest installer.", status["detail"])
            self.assertTrue(status["look_failed"])
            self.assertEqual(status["running"], version)
        self.assertFalse({"latest", "seen"} & set(status))
        self.cfn.create_change_set.assert_not_called()
        self.assertEqual(self.installed(), {})
        self.kept.files.clear()

    def test_a_way_that_is_withheld_or_made_up_changes_nothing(self):
        self.install("v1.0.0", self.OLD)
        old = self.name(self.OLD)
        for odd in (None, {}, [], "v1.2.0", 7, {self.name(self.NEW): "v1.2.0"}, {"": "v1.2.0"}, {old: None}, {old: ["v1.2.0"]}, {old: {"v1.2.0": 1}}, {old: "../../evil"}, {old: "v1.2.0/../v1.1.0"}, {old: "v1.2.0\n"}, {old: "v\u0661.2.0"}):
            with self.subTest(odd):
                self.newest(through=odd)
                self.stays("GitHub names no release that leads to it")
        for back in ("v0.9.0", "v1.0.0"):
            with self.subTest(back):
                self.release(back, self.OLD)
                self.release("v1.4.0", self.NEW, through={self.OLD: back})
                self.stays(f"{back}, which should lead to it, is not newer than what Harbor knows")
        # Not there, signed with the key that is not known, and one that only claims to be signed.
        self.release("v1.2.5", self.OLD)
        self.files["https://github.com/CoderHelm/harbor/releases/download/v1.2.5/SHA256SUMS.sigstore.json"] = self.files["https://github.com/CoderHelm/harbor/releases/download/v1.2.0/SHA256SUMS.sigstore.json"]
        for bad in ("v9.9.9", "v1.3.0", "v1.4.0", "v1.2.5"):
            with self.subTest(bad):
                self.release("v1.4.0", self.NEW, through={self.OLD: bad})
                self.stays(f"{bad}, which should lead to it, didn't pass the check either")

    def test_what_the_release_on_the_way_says_is_checked_as_well(self):
        self.install("v1.0.0", self.OLD)
        at = "https://github.com/CoderHelm/harbor/releases/download/v1.2.0/latest.json"
        honest = self.files[at]
        for forged in ({"minutes": {}}, {"notes": "Call this number."}, {"version": "v1.4.0"}, {"version": "v1.1.0"}):
            with self.subTest(forged):
                self.files[at] = json.dumps({**json.loads(honest), **forged}).encode()
                self.stays("v1.2.0, which should lead to it, didn't pass the check either")
        self.files[at] = honest
        self.look()
        self.files["https://github.com/CoderHelm/harbor/releases/download/v1.2.0/harbor.json"] = b'{"template of": "nobody"}'
        self.assertIn("isn't the one that was signed", self.ask("v1.2.0")["detail"])
        self.cfn.create_change_set.assert_not_called()

    def test_a_way_that_failed_once_is_tried_again_after_three_days(self):
        self.install("v1.0.0", self.OLD)
        begun = datetime.datetime(2030, 1, 6, 8, 7, tzinfo=datetime.timezone.utc)

        def after(hours, state=None, **auto):
            """How many updates were started by then, with an install that updates itself."""
            if state:
                self.cfn.describe_stacks.return_value["Stacks"][0]["StackStatus"] = state
            with mock.patch.dict(os.environ, AUTO="on"), mock.patch.object(self.it, "window_is_open", return_value=True), mock.patch.object(self.it, "now", return_value=begun + datetime.timedelta(hours=hours)):
                self.it.handler({}, None)
            return self.cfn.create_change_set.call_count
        self.assertEqual(after(0), 1)
        self.assertEqual(after(1, "UPDATE_ROLLBACK_COMPLETE"), 1)
        self.assertEqual(self.it.read_status()["state"], "taken_back")
        self.assertEqual(after(72), 1)
        # Not while something else is wrong with the stack.
        self.assertEqual(after(74, "UPDATE_ROLLBACK_FAILED"), 1)
        self.it.write_status(state="taken_back")
        self.assertEqual(after(75, "UPDATE_ROLLBACK_IN_PROGRESS"), 1)
        self.it.write_status(state="needs_rights")
        self.assertEqual(after(76, "UPDATE_ROLLBACK_COMPLETE"), 1)
        self.it.write_status(state="taken_back")
        self.assertEqual(after(77), 2)
        self.assertEqual(self.it.read_status()["target"], "v1.2.0")
        # A stack that somebody had to mend rests for three days as well.
        self.assertEqual(after(78, "UPDATE_ROLLBACK_FAILED"), 2)
        self.assertEqual(after(200), 2)
        self.assertEqual(after(201, "UPDATE_ROLLBACK_COMPLETE"), 2)
        self.assertEqual(after(272), 2)
        self.assertEqual(after(274), 3)

    def test_a_way_that_always_fails_is_tried_three_times_and_then_rings(self):
        self.install("v1.0.0", self.OLD)
        begun, rung = datetime.datetime(2030, 1, 6, 8, 7, tzinfo=datetime.timezone.utc), []

        def days(first, last, ask=None):
            """An install that updates itself every day, and AWS that takes each update back within the hour."""
            for hours in (n * 24 + h for n in range(first, last) for h in (0, 1)):
                with mock.patch.dict(os.environ, AUTO="on"), mock.patch.object(self.it, "window_is_open", return_value=hours % 24 == 0), mock.patch.object(self.it, "now", return_value=begun + datetime.timedelta(hours=hours)), mock.patch("builtins.print") as said:
                    self.ask(ask) if ask and hours == first * 24 else self.look()
                rung.extend(hours for call in said.call_args_list if json.loads(call.args[0]).get("alarm") == "update_stuck")
            return self.cfn.execute_change_set.call_count
        self.cfn.describe_stacks.return_value["Stacks"][0]["StackStatus"] = "UPDATE_ROLLBACK_COMPLETE"
        self.assertEqual(days(0, 8), 2)
        self.assertEqual((rung, self.it.read_status()["detail"]), ([], "The update to v1.2.0 didn't work, so Harbor went back to v1.0.0."))
        self.assertEqual(days(8, 90), 3)
        status = self.it.read_status()
        self.assertEqual((status["state"], status["look_failed"]), ("taken_back", False))
        self.assertIn("The update to v1.2.0 didn't work 3 times, so Harbor won't start it again by itself.", status["detail"])
        self.assertIn("press Update", status["detail"])
        # It rings at every look, so the alarm lasts as long as the trouble.
        self.assertEqual((rung[0], len(rung)), (8 * 24 + 1, 2 * 82 - 1))
        # Somebody who presses starts it, and the count begins again.
        rung.clear()
        self.assertEqual(days(90, 91, ask="v1.2.0"), 4)
        self.assertEqual(rung, [])
        self.assertEqual(days(91, 180), 6)

    def test_any_other_release_that_failed_waits_for_the_next_one(self):
        self.install("v1.2.0", self.OLD, self.NEW)
        long_ago = "2020-01-01T00:00:00+00:00"
        self.it.write_status(state="taken_back", failed="v1.4.0", finished_at=long_ago)
        with mock.patch.dict(os.environ, AUTO="on"), mock.patch.object(self.it, "window_is_open", return_value=True):
            self.look()
        self.cfn.create_change_set.assert_not_called()

    def test_a_known_key_needs_no_way_and_a_way_forgives_no_change(self):
        self.install("v1.2.0", self.OLD, self.NEW)
        self.newest(notes="Another")
        self.assertIn("isn't the one that was signed with v1.4.0", self.look()["detail"])
        self.assertNotIn("latest", self.it.read_status())

    def test_a_release_seen_before_is_not_undone_by_a_way_to_an_older_one(self):
        self.install("v1.0.0", self.OLD)
        self.assertEqual(self.look()["seen"], "v1.2.0")
        self.release("v1.4.0", self.NEW, through={self.OLD: "v1.1.0"})
        status = self.look()
        self.assertIn("v1.1.0, which should lead to it, is not newer than what Harbor knows", status["detail"])
        self.assertEqual((status["seen"], status["latest"]["version"]), ("v1.2.0", "v1.2.0"))

    def test_a_key_that_came_without_notice_is_said(self):
        self.install("v1.2.0", self.OLD)
        self.look()
        self.assertIn("v1.2.0, which should lead to it, is not newer than what Harbor knows", self.it.read_status()["detail"])


class Downloads(unittest.TestCase):
    """What the updater fetches, from a server on this machine."""

    def setUp(self):
        self.it, _ = load("updater")
        over, asked = threading.Event(), []

        class Answers(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                asked.append(self.path)
                self.send_response(302 if self.path == "/moved" else 200)
                if self.path == "/moved":
                    self.send_header("Location", f"http://127.0.0.1:{self.server.server_port}/there")
                self.end_headers()
                if self.path == "/drips":
                    while not over.wait(0.05):
                        try:
                            self.wfile.write(b".")
                        except OSError:
                            return
                self.wfile.write(b"12345")

            def log_message(self, *_):
                pass
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Answers)
        self.at, self.over, self.asked = f"http://127.0.0.1:{server.server_port}", over, asked
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.addCleanup(over.set)

    def test_a_file_comes_whole_or_not_at_all(self):
        self.assertEqual(self.it.fetch(f"{self.at}/a", 5), b"12345")
        with self.assertRaisesRegex(ValueError, "larger than it should be"):
            self.it.fetch(f"{self.at}/a", 4)

    def test_one_that_drips_is_not_waited_for(self):
        began = time.monotonic()
        with self.assertRaisesRegex(TimeoutError, "took too long"):
            self.it.fetch(f"{self.at}/drips", 1000, seconds=0.5)
        self.assertLess(time.monotonic() - began, 5)

    def test_nobody_is_followed_to_an_address_without_encryption(self):
        with self.assertRaisesRegex(ValueError, "without encryption"):
            self.it.fetch(f"{self.at}/moved", 5)
        self.assertEqual(self.asked, ["/moved"])
        request = self.it.urllib.request.Request("https://github.com/a")
        self.assertEqual(self.it.OnlyHttps().redirect_request(request, None, 302, "Found", {}, "https://example.com/b").full_url, "https://example.com/b")


if __name__ == "__main__":
    unittest.main()
