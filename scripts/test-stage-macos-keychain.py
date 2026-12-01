"""Offline policy checks. No security or codesign invocation."""
import datetime
import hashlib
import plistlib
import shutil
import tempfile
from unittest.mock import patch
import runpy
from pathlib import Path
import unittest

stage = runpy.run_path(str(Path(__file__).with_name("stage-macos-keychain.py")))
bundle, app_id, team_key, bookmark = (stage[k] for k in ["BUNDLE", "APP_ID", "TEAM", "BOOKMARK"])
team = "A123456789"
now = datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None)
cert = b"synthetic-profile-leaf"
identity = hashlib.sha1(cert).hexdigest().upper()


def profile():
    return {"Platform": ["OSX"], "TeamIdentifier": [team], "ApplicationIdentifierPrefix": [team],
            "CreationDate": now - datetime.timedelta(days=1), "ExpirationDate": now + datetime.timedelta(days=1),
            "DeveloperCertificates": [cert], "Entitlements": {app_id: team + "." + bundle, team_key: team,
                "keychain-access-groups": [team + ".*"], "com.apple.security.get-task-allow": True}}


class Policy(unittest.TestCase):
    def check(self, candidate, original=None):
        return stage["entitlements"](candidate, identity, original or {}, now)

    def test_claims_only_private_app_identity_and_original_bookmark(self):
        for original in [{}, {bookmark: True}]:
            self.assertEqual(self.check(profile(), original),
                             {**original, app_id: team + "." + bundle, team_key: team})

    def test_incompatible_profiles(self):
        for change in [{"DeveloperCertificates": [b"other"]}, {"ExpirationDate": now},
                       {"CreationDate": now + datetime.timedelta(days=1)}, {"Platform": ["iOS"]},
                       {"TeamIdentifier": []}, {"ApplicationIdentifierPrefix": ["Z1234567890"]},
                       {"Entitlements": {app_id: team + ".*", team_key: team}},
                       {"Entitlements": {app_id: team + "." + bundle, team_key: "OTHER"}}]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.check({**profile(), **change})

    def test_rejects_malformed_profile_types(self):
        for value, reason in [([], "profile dictionary"), ({**profile(), "Entitlements": []}, "entitlement dictionary"),
                              ({**profile(), "DeveloperCertificates": cert}, "array of DER"),
                              ({**profile(), "DeveloperCertificates": [cert, 0]}, "array of DER")]:
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                self.check(value)

    def test_refuses_any_expanded_source_permissions(self):
        for original in [{"keychain-access-groups": [team + ".*"]}, {bookmark: 1}, {"get-task-allow": True}]:
            with self.subTest(original=original), self.assertRaises(ValueError):
                self.check(profile(), original)


    def test_stages_verified_copy_and_rejects_altered_output(self):
        for plugin_host, tamper, reject_renderer in [(False, False, False), (False, True, False),
                                                      (True, False, False), (True, False, True)]:
            with self.subTest(plugin_host=plugin_host, tamper=tamper, reject_renderer=reject_renderer), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                source = root / "ordinary.app"
                contents = source / "Contents"
                contents.mkdir(parents=True)
                (contents / "Info.plist").write_bytes(plistlib.dumps({
                    "CFBundleIdentifier": bundle, "CFBundleExecutable": "UiPilot_tools"}))
                if plugin_host:
                    (contents / "XPCServices/PluginRuntime.xpc").mkdir(parents=True)
                    (contents / "Helpers/UiPilot Plugin Renderer.app").mkdir(parents=True)
                supplied = root / "input.profile"
                supplied.write_bytes(b"synthetic CMS bytes")
                candidate = root / "candidate.app"
                signed = None
                requirement_checks = []

                probes = []
                def mock_run(tool, *args, **kwargs):
                    nonlocal signed
                    if isinstance(tool, Path):
                        self.assertEqual(tool.name, "UiPilot_tools")
                        self.assertEqual(kwargs["timeout"], 120)
                        probes.append(args[0])
                        if args[0] == "--plugin-runtime-preflight":
                            return b'{"status":"eligibleNotConnected","connectionsCreated":0}'
                        self.assertEqual(args[0], "--plugin-renderer-preflight")
                        if reject_renderer:
                            return b'{"status":"blockedSigningIdentity","rendererStarts":0}'
                        return b'{"status":"eligibleNotStarted","rendererStarts":0}'
                    if tool.endswith("/ditto"):
                        shutil.copytree(*args)
                    elif tool.endswith("/security"):
                        if args[0] == "cms":
                            self.assertEqual(args[-1].read_bytes(), supplied.read_bytes())
                            return plistlib.dumps(profile())
                        return f'  1) {identity} "Synthetic signer"'.encode()
                    elif tool.endswith("/codesign"):
                        if args[0] == "--verify" and "--deep" not in args:
                            self.assertEqual(args, ("--verify", "--strict",
                                f'-R=identifier "{bundle}" and anchor apple generic and certificate leaf[subject.OU] = "{team}"',
                                args[-1]))
                            self.assertEqual(args[-1].name, "UiPilot.app")
                            requirement_checks.append(signed is not None)
                        if "--xml" in args:
                            return plistlib.dumps({} if signed is None else signed)
                        if "--force" in args:
                            signed = plistlib.loads(args[args.index("--entitlements") + 1].read_bytes())
                            if tamper:
                                signed["unexpected"] = True
                        if args[0] == "-d" and "--xml" not in args:
                            self.assertEqual(len(args), 3)
                            option, separator, prefix = args[1].partition("=")
                            self.assertEqual((option, separator), ("--extract-certificates", "="))
                            Path(prefix + "0").write_bytes(cert)
                    return b""

                with patch.dict(stage["stage"].__globals__, run=mock_run):
                    if tamper or reject_renderer:
                        message = "signed entitlements differ" if tamper else "renderer-preflight rejected"
                        with self.assertRaisesRegex(ValueError, message):
                            stage["stage"](source, supplied, identity, candidate, plugin_host)
                        self.assertFalse(candidate.exists())
                    else:
                        stage["stage"](source, supplied, identity, candidate, plugin_host)
                        self.assertEqual((candidate / "Contents/embedded.provisionprofile").read_bytes(),
                                         supplied.read_bytes())
                self.assertEqual(requirement_checks, [False, True] if plugin_host else [True])
                self.assertEqual(probes, ["--plugin-runtime-preflight", "--plugin-renderer-preflight"] if plugin_host else [])
                self.assertFalse((contents / "embedded.provisionprofile").exists())


if __name__ == "__main__":
    unittest.main()
