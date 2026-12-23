"""The check behind the status page, with Harbor and AWS replaced by fakes."""
import datetime
import importlib.util
import io
import json
import os
import pathlib
import sys
import types
import unittest
from unittest import mock

FILE = pathlib.Path(__file__).resolve().parent.parent / "status" / "check.py"


class Refused(Exception):
    def __init__(self, code):
        super().__init__(code)
        self.response = {"Error": {"Code": code}}


def load(**environment):
    names = {"boto3": types.ModuleType("boto3"), "botocore": types.ModuleType("botocore"), "botocore.config": types.ModuleType("botocore.config"), "botocore.exceptions": types.ModuleType("botocore.exceptions")}
    aws = {}
    names["boto3"].client = lambda service, **_: aws.setdefault(service, mock.MagicMock())
    names["botocore.config"].Config = lambda **_: None
    names["botocore.exceptions"].ClientError = Refused
    with mock.patch.dict(sys.modules, names):
        spec = importlib.util.spec_from_file_location("check", FILE)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    module.E = {"WATCH": "harbor.example.com", "BUCKET": "bucket", "REGION": "us-east-1", **environment}
    module.time = types.SimpleNamespace(sleep=lambda _: None)
    return module, aws


GOOD = {"/": b"<!doctype html><html>", "/v1/health": b'{"version":"1.0.0"}', "/v1/ready": b'{"ok":true}'}


class Check(unittest.TestCase):
    def setUp(self):
        mock.patch("builtins.print").start()
        self.addCleanup(mock.patch.stopall)
        self.it, self.aws = load()
        self.at = datetime.datetime(2027, 1, 5, 10, 0, tzinfo=datetime.timezone.utc)
        self.it.now = lambda: self.at

    def run_with(self, answers, before=None):
        def fetch(path, **_):
            answer = answers[path]
            if isinstance(answer, Exception):
                raise answer
            return 200, answer
        self.it.fetch = fetch
        s3 = self.aws["s3"] = mock.MagicMock()
        s3.get_object.side_effect = None if before else Refused("NoSuchKey")
        s3.get_object.return_value = {"Body": io.BytesIO(json.dumps(before or {}).encode())}
        self.it.handler({}, None)
        return json.loads(s3.put_object.call_args.kwargs["Body"])

    def test_a_first_look_counts_one_and_makes_up_no_history(self):
        state = self.run_with(GOOD)
        self.assertEqual([p["id"] for p in state["parts"]], ["sign-in", "api", "database"])
        for part in state["parts"]:
            self.assertTrue(part["ok"])
            self.assertEqual(part["days"], {"2027-01-05": [1, 0]})

    def test_what_fails_says_since_when_and_what_works_is_not_blamed(self):
        before = self.run_with(GOOD)
        self.at += datetime.timedelta(minutes=1)
        down = self.run_with({**GOOD, "/v1/ready": TimeoutError("no answer")}, before)
        self.at += datetime.timedelta(minutes=1)
        down = self.run_with({**GOOD, "/v1/ready": b'{"ok":false}'}, down)
        parts = {p["id"]: p for p in down["parts"]}
        self.assertEqual((parts["database"]["ok"], parts["database"]["since"], parts["database"]["days"]), (False, "2027-01-05T10:01:00Z", {"2027-01-05": [3, 2]}))
        self.assertEqual((parts["api"]["ok"], parts["api"]["since"]), (True, "2027-01-05T10:00:00Z"))

    def test_days_older_than_ninety_go_and_missed_days_stay_missing(self):
        old = {"id": "api", "name": "API", "ok": True, "since": "x", "days": {"2026-10-07": [9, 0], "2026-10-08": [9, 1]}}
        state = self.run_with(GOOD, {"at": "x", "parts": [old]})
        self.assertEqual(next(p for p in state["parts"] if p["id"] == "api")["days"], {"2026-10-08": [9, 1], "2027-01-05": [1, 0]})

    def test_one_lost_packet_is_no_outage(self):
        answers = iter([TimeoutError(), True])

        def look():
            answer = next(answers)
            if isinstance(answer, Exception):
                raise answer
            return answer
        self.assertTrue(self.it.seen("api", look))

    def test_history_is_not_wiped_when_it_cannot_be_read(self):
        self.it.fetch = lambda path, **_: (200, GOOD[path])
        s3 = self.aws["s3"] = mock.MagicMock()
        s3.get_object.side_effect = Refused("SlowDown")
        with self.assertRaises(Refused):
            self.it.handler({}, None)
        s3.put_object.assert_not_called()

    def test_payments_and_mail_fail_when_an_alarm_rings_or_sending_is_stopped(self):
        self.it.E.update(INSTALL="harbor-prod", MAILS="yes")
        self.aws["lambda"] = mock.MagicMock()
        self.aws["lambda"].get_function_configuration.return_value = {"State": "Active", "LastUpdateStatus": "Successful"}
        self.aws["cloudwatch"] = mock.MagicMock()
        self.aws["cloudwatch"].describe_alarms.side_effect = lambda AlarmNames, StateValue: {"MetricAlarms": [n for n in AlarmNames if n == "harbor-prod-payments-stuck"]}
        self.aws["sesv2"] = mock.MagicMock()
        self.aws["sesv2"].get_account.return_value = {"SendingEnabled": True, "EnforcementStatus": "HEALTHY"}
        ok = {p["id"]: p["ok"] for p in self.run_with(GOOD)["parts"]}
        self.assertEqual((ok["payments"], ok["email"]), (False, True))
        self.aws["sesv2"].get_account.return_value = {"SendingEnabled": False}
        self.assertFalse({p["id"]: p["ok"] for p in self.run_with(GOOD)["parts"]}["email"])

    def test_the_schedule_is_read_with_a_key_that_is_never_printed(self):
        self.it.E.update(CLUB="club", KEY="/harbor-status/key", CLUB_HOST="club.example.com")
        self.aws["ssm"] = mock.MagicMock()
        self.aws["ssm"].get_parameter.return_value = {"Parameter": {"Value": "secret"}}
        asked = []

        def fetch(path, host=None, key=None):
            asked.append((path, host, key))
            return 200, GOOD.get(path, b'{"error":"no"}')
        self.it.fetch = fetch
        with mock.patch("builtins.print") as printed:
            looked = {part: self.it.seen(part, look) for part, _, look in self.it.parts()}
        self.assertFalse(looked["booking"])
        self.assertIn(("/v1/schedule?club_id=club&from=2027-01-05&to=2027-01-05", "club.example.com", "secret"), asked)
        self.assertNotIn("secret", str(printed.call_args_list))


if __name__ == "__main__":
    unittest.main()
