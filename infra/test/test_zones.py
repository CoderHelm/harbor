import importlib.util
import pathlib
import subprocess
import tempfile
import unittest

HERE = pathlib.Path(__file__).parents[1] / "zones"
spec = importlib.util.spec_from_file_location("zones", HERE / "zones.py")
zones = importlib.util.module_from_spec(spec)
spec.loader.exec_module(zones)

RULES = """\
# A town that gives up summer time in 2031.
Rule Town 2020 2030 - Mar 10 1:00u 1:00 S
Rule Town 2020 2030 - Nov 10 1:00u 0 -
Zone Test/Town -5:30 Town T%s
Link Test/Town Test/Also
"""


class Zones(unittest.TestCase):
    def test_a_line_holds_every_change(self):
        made = zones.rules({"town": RULES})
        self.assertEqual(made["Test/Also"], "= Test/Town")
        words = made["Test/Town"].split()
        self.assertEqual(words[:5], ["-5:30", "2020-03-10T01:00", "-4:30", "2020-11-10T01:00", "-5:30"])
        self.assertEqual((words[-2:], len(words)), (["2030-11-10T01:00", "-5:30"], 1 + 2 * 22))

    def test_a_change_is_told_with_its_zones_and_its_day(self):
        old = zones.rules({"town": RULES})
        new = zones.rules({"town": RULES.replace("2030 - Nov", "2029 - Nov") + "Zone Test/New 0 - UTC\n"})
        said = zones.told(old, new, "2026-01-01T00:00")
        self.assertEqual(said, ["From 2030-11-10T01:00 UTC Test/Also, Test/Town is at -4:30 hours from UTC and not at -5:30.", "Test/New is new."])
        self.assertEqual(zones.told(old, old, "2026-01-01T00:00"), [])
        self.assertEqual(zones.told(new, old, "2026-01-01T00:00")[-1], "Test/New is gone.")

    def test_an_archive_nobody_signed_is_refused(self):
        with self.assertRaisesRegex(zones.Bad, "not signed"):
            zones.signed(b"rules", b"no signature")

    def test_an_archive_somebody_else_signed_is_refused(self):
        with tempfile.TemporaryDirectory() as home:
            gpg = ["gpg", "--homedir", home, "--batch", "--quiet", "--pinentry-mode", "loopback", "--passphrase", ""]
            subprocess.run([*gpg, "--quick-gen-key", "someone@example.com", "ed25519", "sign", "never"], check=True, capture_output=True)
            signature = subprocess.run([*gpg, "--detach-sign"], input=b"rules", check=True, capture_output=True).stdout
            subprocess.run(["gpgconf", "--homedir", home, "--kill", "all"], check=False)
            with self.assertRaisesRegex(zones.Bad, "not signed"):
                zones.signed(b"rules", signature)

    def test_the_file_is_as_the_script_writes_it(self):
        text = zones.FILE.read_text(encoding="utf-8")
        release, found = zones.read(text)
        self.assertRegex(release, "^20[0-9]{2}[a-z]{1,2}$")
        self.assertEqual(text, zones.HEAD + f"release {release}\n" + "".join(f"{name} {line}\n" for name, line in sorted(found.items())))
        self.assertGreater(len(found), 590)


if __name__ == "__main__":
    unittest.main()
