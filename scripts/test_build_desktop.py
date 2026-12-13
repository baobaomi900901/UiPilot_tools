from contextlib import nullcontext
from datetime import date
import json
import os
from pathlib import Path
import runpy
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch


SCRIPTS = Path(__file__).resolve().parent
with patch.object(sys, "path", [str(SCRIPTS), *sys.path]):
    build = runpy.run_path(str(SCRIPTS / "build-desktop.py"))


class DesktopBuildTests(unittest.TestCase):
    def test_menu_maps_the_first_choice_to_the_local_host(self):
        for host, expected in (("win32", ["windows", "plugins", "prepare-app", "prepare-plugins", "inspect", "publish", "resume"]),
                               ("darwin", ["macos", "plugins", "prepare-app", "prepare-adhoc", "cloud-setup", "prepare-cloud", "publish-both", "prepare-plugins", "inspect", "publish", "resume"]), ("linux", ["plugins"])):
            with self.subTest(host=host):
                self.assertEqual([key for key, _ in build["menu_targets"](host)], expected)

    def test_windows_local_plugin_worker_inherits_only_sanitized_environment(self):
        def child(*args, **kwargs):
            self.assertTrue(kwargs.get("env") is None)
            self.assertFalse("GH_TOKEN" in os.environ or "TAURI_SIGNING_PRIVATE_KEY" in os.environ)
            return "captured"
        output = Mock()
        output.run.side_effect = output.capture.side_effect = child
        with patch.object(sys, "platform", "win32"), patch.dict(os.environ, {
            "GH_TOKEN": "test", "TAURI_SIGNING_PRIVATE_KEY": "test"
        }):
            token = build["BUILD_OUTPUT"].set(output)
            try:
                build["run"]("node", "cli", stage="test")
                self.assertEqual(build["run"]("node", "cli", stage="test", capture=True), "captured")
            finally:
                build["BUILD_OUTPUT"].reset(token)
            self.assertEqual(os.environ["GH_TOKEN"], "test")
            self.assertEqual(os.environ["TAURI_SIGNING_PRIVATE_KEY"], "test")

    def test_release_actions_bypass_local_build(self):
        with patch("release_batch.dispatch", return_value=0) as dispatch, patch("package.execute") as local:
            self.assertEqual(build["main"](["resume", "--batch", "app-1.0.0"]), 0)
            self.assertEqual(dispatch.call_args.args[0], ["resume", "--batch", "app-1.0.0"])
            local.assert_not_called()

    def test_rebuild_choice_requires_the_current_platform_source(self):
        choices = build["screenshot_choices"]
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp) / "tools"
            root.mkdir()
            mac = root.parent / "mac_acc"
            win = root.parent / "rust_uia"
            with patch.dict(os.environ, {"UIPILOT_MAC_ACC_ROOT": str(mac),
                                         "UIPILOT_RUST_UIA_ROOT": str(win)}):
                def modes(platform):
                    return [mode for mode, _ in choices(root, platform, "0.22.1-dev")]
                self.assertEqual(modes("windows"), ["reuse"])
                self.assertEqual(modes("macos"), ["reuse"])
                (mac / "scripts").mkdir(parents=True)
                (mac / "scripts/build-package.py").touch()
                self.assertEqual(modes("macos"), ["reuse", "rebuild"])
                self.assertEqual(modes("windows"), ["reuse"])
                (win / "src").mkdir(parents=True)
                (win / "Cargo.toml").touch()
                (win / "src/main.rs").touch()
                self.assertEqual(modes("windows"), ["reuse", "rebuild"])
                (mac / "scripts/build-package.py").unlink()
                self.assertEqual(modes("macos"), ["reuse"])
                self.assertEqual([mode for mode, _ in choices(root, "macos", "0.22.1")],
                                 ["reuse", None])

    def test_interactive_host_versions(self):
        choose = build["select_host_version"]
        cases = [
            ([0], [], ("test", None)),
            (None, [], None),
            ([1], [""], ("release", "0.22.1")),
            ([1], ["0.22.x", "0.22.2-dev", "65536.0.0", "00.22.2", "0.22.2"], ("release", "0.22.2")),
            ([2], ["0.22.2"], ("setup", "0.22.2")),
            ([1], ["q"], None),
        ]
        for selection, responses, version in cases:
            with self.subTest(selection=selection, responses=responses):
                with patch.dict(choose.__globals__, {"menu": lambda *_: selection}), \
                     patch("builtins.input", side_effect=responses), patch("builtins.print"):
                    self.assertEqual(choose("0.22.1", "windows"), version)

    def test_windows_cli_dispatch_and_scoped_environment(self):
        main = build["main"]
        new_run = Mock(return_value=object())
        execute = Mock(return_value=7)
        for flags, edition, mode in (
            ([], "setup", "setup"),
            (["--edition", "test"], "test", "portable"),
            (["--edition", "release"], "release", "portable"),
            (["--edition", "setup"], "setup", "setup"),
        ):
            with self.subTest(flags=flags), patch("sys.platform", "win32"), \
                 patch("shutil.which", return_value="node"), patch("subprocess.check_output", return_value=b"22"), \
                 patch("pathlib.Path.is_file", return_value=True), \
                 patch("package.read_json", return_value={"version": "0.22.1"}), \
                 patch("package.new_run", new_run), patch("package.execute", execute), \
                 patch.dict(os.environ, {"UIPILOT_SCREENSHOT_COMPONENT_MODE": "reuse"}), \
                 patch("sys.stdout", Mock()), patch("sys.stderr", Mock()):
                self.assertEqual(main(["windows", "--verbose", "--screenshot-components", "rebuild", *flags]), 7)
                self.assertEqual(os.environ["UIPILOT_SCREENSHOT_COMPONENT_MODE"], "reuse")
                self.assertEqual(new_run.call_args.kwargs["edition"], edition)
                self.assertEqual(new_run.call_args.kwargs["mode"], mode)
                execute.assert_called_with(new_run.return_value, verbose=True)

    def test_invalid_combinations_fail_before_preflight_or_build(self):
        for argv in (
            ["windows", "--edition", "test", "--version", "1.2.3"],
            ["macos", "--edition", "setup"],
            ["plugins", "--edition", "test"],
            ["plugins", "--version", "1.2.3"],
            ["plugins", "--screenshot-components", "reuse"],
            ["windows", "--source", "plugin"],
            ["windows", "--reviewed-g0-app", "reviewed"],
            ["macos", "--reviewed-g0-app", "reviewed", "--screenshot-components", "rebuild"],
        ):
            with self.subTest(argv=argv), patch("package.new_run") as task, \
                 patch("subprocess.check_output") as preflight, patch("sys.stderr", Mock()), \
                 self.assertRaises(SystemExit) as raised:
                build["main"](argv)
            self.assertEqual(raised.exception.code, 2)
            task.assert_not_called()
            preflight.assert_not_called()

    def test_interactive_tests_capture_date_once_and_can_cancel_before_task(self):
        main = build["main"]
        for component_choice, canceled in ((None, True), ([0], False)):
            clock = Mock()
            clock.today.return_value = date(2026, 1, 2)

            def select(mode, labels):
                if mode == "components":
                    clock.today.return_value = date(2026, 1, 3)
                    return component_choice
                return [0]

            selected = Mock(side_effect=select)
            terminal = Mock()
            terminal.isatty.return_value = True
            with self.subTest(canceled=canceled), patch("sys.platform", "win32"), \
                 patch("sys.stdin", terminal), patch("sys.stderr", terminal), patch("sys.stdout", Mock()), \
                 patch.dict(main.__globals__, menu=selected, date=clock), \
                 patch("provider_build.source_root", return_value=Path("provider")), \
                 patch("shutil.which", return_value="node"), patch("subprocess.check_output", return_value=b"22"), \
                 patch("pathlib.Path.is_file", return_value=True), patch("builtins.input") as version_prompt, \
                 patch("package.read_json", return_value={"version": "0.22.1"}), \
                 patch("package.new_run") as task, patch("package.execute", return_value=0):
                self.assertEqual(main([]), 0)
            version_prompt.assert_not_called()
            self.assertEqual(selected.call_args_list[1].args[1], ["测试版", "正式版", "正式版 Setup 包"])
            if canceled:
                clock.today.assert_not_called()
                task.assert_not_called()
            else:
                clock.today.assert_called_once()
                self.assertEqual(task.call_args.kwargs["app_version"], "0.22.1-test.26.1.3")
                self.assertEqual(task.call_args.kwargs["display_version"], "0.22.1_test_26.01.03")

    def test_mac_edition_menu_excludes_setup(self):
        choose = build["select_host_version"]
        menu = Mock(return_value=[0])
        with patch.dict(choose.__globals__, menu=menu):
            self.assertEqual(choose("0.22.1", "macos"), ("test", None))
        menu.assert_called_once_with("edition", ["测试版", "正式版"])

    def test_explicit_mac_test_defaults_to_locked_components(self):
        main = build["main"]
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            app = root / "UiPilot_tools.app"
            app.mkdir()
            mac_build = Mock(return_value=app)
            clock = Mock()
            clock.today.return_value = date(2026, 1, 2)
            with patch.dict(main.__globals__, build_mac=mac_build, date=clock, OUTPUT=root), \
                 patch("sys.platform", "darwin"), patch("platform.machine", return_value="arm64"), \
                 patch("shutil.which", return_value="node"), patch("subprocess.check_output", return_value=b"22"), \
                 patch("pathlib.Path.is_file", return_value=True), \
                 patch("package.read_json", return_value={"version": "0.22.1"}), patch("builtins.print"):
                self.assertEqual(main(["macos", "--edition", "test"]), 0)
            mac_build.assert_called_once_with(None, "0.22.1-test.26.1.2", "reuse",
                                              display_version="0.22.1_test_26.01.02")

    def test_mac_bundle_summary_hashes_paths_and_contents(self):
        summarize = build["mac_app_summary"]
        with tempfile.TemporaryDirectory() as temp:
            app = Path(temp) / "Example.app"
            app.mkdir()
            item = app / "binary"
            item.write_bytes(b"app bytes")
            summary = summarize(app)
            self.assertIn("9 字节", summary)
            self.assertIn("SHA256", summary)
            item.rename(app / "renamed")
            self.assertNotEqual(summarize(app), summary)

    def test_mac_app_receipt_failure_does_not_publish(self):
        build_mac = build["build_mac"]
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            output = root / "packages"
            def build_step(*args, **kwargs):
                if args[0] == "ditto":
                    args[2].mkdir()
                    (args[2] / "binary").write_bytes(b"App bytes")

            with patch.dict(build_mac.__globals__, OUTPUT=output, mac_build_environment=lambda: {},
                            run=build_step), \
                 patch("subprocess.check_output", return_value='{"target_directory": "target"}'), \
                 patch("package.hash_file", side_effect=OSError("receipt failed")), \
                 self.assertRaisesRegex(OSError, "receipt failed"):
                build_mac(None, "0.22.1")
            self.assertEqual(list((output / "macos").iterdir()), [])

    def test_mac_acc_rebuild_uses_captured_report_and_checks_receipt(self):
        build_mac = build["build_mac"]
        for valid, cache_error in ((True, False), (False, False), (True, True)):
            with self.subTest(valid=valid, cache_error=cache_error), tempfile.TemporaryDirectory() as temp:
                root = Path(temp).resolve()
                source = root / "mac_acc"
                script = source / "scripts/build-package.py"
                script.parent.mkdir(parents=True)
                script.touch()
                logger = Mock()

                def source_build(args, **kwargs):
                    target = Path(args[-1])
                    target.mkdir(parents=True)
                    manifest = target / "manifest.json"
                    manifest.write_bytes(b"MAC ACC")
                    digest = build_mac.__globals__["package"].hash_file(manifest) if valid else "0" * 64
                    return json.dumps({"output": str(target), "manifest_sha256": digest})

                logger.capture.side_effect = source_build
                token = build_mac.__globals__["BUILD_OUTPUT"].set(logger)
                try:
                    with patch.dict(build_mac.__globals__, ROOT=root, OUTPUT=root / "packages",
                                    mac_build_environment=lambda: {}), \
                         patch("subprocess.check_output") as bare_capture, \
                         patch.dict(os.environ, {"UIPILOT_MAC_ACC_ROOT": str(source)}):
                        if cache_error:
                            current = root / "artifacts/provider-build/mac-acc/current.json"
                            current.parent.mkdir(parents=True)
                            current.write_text("old pointer")

                            def publish(args, **kwargs):
                                output = args[args.index("--output") + 1]
                                (output / "UiPilot_tools.app").mkdir(parents=True)

                            logger.run.side_effect = publish
                            with patch("package.write_json", side_effect=OSError("cache denied")), \
                                 patch("builtins.print") as emit:
                                result = build_mac(None, "0.22.1", "rebuild")
                            self.assertTrue(result.is_dir())
                            self.assertEqual(current.read_text(), "old pointer")
                            self.assertTrue(any("cache denied" in str(call.args[0]) and str(result) in str(call.args[0])
                                                for call in emit.call_args_list))
                        elif valid:
                            build_mac(None, "0.22.1", "rebuild")
                            logger.run.assert_called_once()
                            self.assertTrue((root / "artifacts/provider-build/mac-acc/current.json").is_file())
                        else:
                            with self.assertRaisesRegex(ValueError, "清单不匹配"):
                                build_mac(None, "0.22.1", "rebuild")
                            logger.run.assert_not_called()
                        bare_capture.assert_not_called()
                        logger.capture.assert_called_once()
                finally:
                    build_mac.__globals__["BUILD_OUTPUT"].reset(token)

    def test_mac_elements_runtime_receipt_failure_uses_staged_app(self):
        elements = runpy.run_path(str(SCRIPTS / "build-macos-screenshot-elements.py"))["build"]
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp) / "final"

            def helper(args, **kwargs):
                if args[0] == "cargo":
                    return '{"target_directory": "target"}'
                if args[0] == "ditto":
                    args[-1].mkdir()
                return ""

            def native(args, **kwargs):
                if args[0] == sys.executable:
                    args[3].mkdir()

            def receipt(app, hash_file):
                self.assertEqual(app.name, "UiPilot_tools.app")
                self.assertNotEqual(app.parent, output)
                self.assertFalse(output.exists())
                raise OSError("receipt failed")

            with patch("platform.system", return_value="Darwin"), patch("platform.machine", return_value="arm64"), \
                 patch.dict(os.environ, {}, clear=True), \
                 patch("subprocess.run", side_effect=native), \
                 patch.dict(elements.__globals__, run=helper, app_receipt=receipt,
                            stage_package=Mock(), embed=Mock(return_value={"embedded_sha256": "digest"}),
                            sha=Mock(return_value="digest")), \
                 self.assertRaisesRegex(OSError, "receipt failed"):
                elements(None, False, None, output, "0.22.1-dev", "cef", "cmake")
            self.assertEqual(list(output.parent.iterdir()), [])

    def test_mac_elements_builder_accepts_test_and_legacy_dev_versions(self):
        elements = runpy.run_path(str(SCRIPTS / "build-macos-screenshot-elements.py"))["build"]
        reached_build = RuntimeError("native build would run next")
        with tempfile.TemporaryDirectory() as temp, \
             patch("platform.system", return_value="Darwin"), patch("platform.machine", return_value="arm64"), \
             patch.dict(elements.__globals__, run=Mock(side_effect=["dirty worktree", reached_build] * 2)):
            output = Path(temp) / "app"
            for version in ("0.22.1-test.26.1.2", "0.22.1-dev"):
                with self.subTest(version=version), self.assertRaisesRegex(RuntimeError, "native build"):
                    elements(None, False, None, output, version, "cef", "cmake")
            with self.assertRaisesRegex(ValueError, "local plugin runtime"):
                elements(None, False, None, output, "0.22.1", "cef", "cmake")

    def test_explicit_plugin_source_uses_only_declared_platforms(self):
        main = build["main"]
        package_plugin = Mock(return_value=Path("done"))
        with tempfile.TemporaryDirectory() as temp, \
             patch.dict(main.__globals__, build_plugins=package_plugin, OUTPUT=Path(temp)), \
             patch("shutil.which", return_value="node"), patch("subprocess.check_output", return_value=b"22"), \
             patch("pathlib.Path.is_file", return_value=True):
            self.assertEqual(main(["plugins", "--source", "notes"]), 0)
        package_plugin.assert_called_once_with([Path("notes").resolve()])

    def test_plugin_build_rejects_invalid_platforms_and_collisions_before_packing(self):
        build_plugins = build["build_plugins"]
        for platforms, message in ((None, "supportedPlatforms"), ([], "supportedPlatforms"),
                                   (["linux"], "supportedPlatforms"), (["windows"], "重复")):
            with self.subTest(platforms=platforms), \
                 patch.dict(build_plugins.__globals__, run=Mock()) as context, \
                 patch("package.manifest", return_value=dict(
                     pluginId="example", version="1.0.0", supportedPlatforms=platforms)):
                with self.assertRaisesRegex(ValueError, message):
                    build_plugins([Path("one"), Path("two")])
                context["run"].assert_not_called()

    def test_plugin_build_validates_declared_platforms_in_order_and_publishes_after_all_pass(self):
        build_plugins = build["build_plugins"]
        first, second = Path("first"), Path("second")
        manifests = {
            first: dict(pluginId="one", version="1.0.0", supportedPlatforms=["windows"]),
            second: dict(pluginId="two", version="1.0.0", supportedPlatforms=["macos", "windows"]),
        }

        def run_plugin(*args, **kwargs):
            if len(args) > 2 and args[2] == "pack":
                Path(args[7]).write_bytes(b"archive")

        with tempfile.TemporaryDirectory() as temp, \
             patch.dict(build_plugins.__globals__, OUTPUT=Path(temp), run=Mock(side_effect=run_plugin)), \
             patch("package.manifest", side_effect=manifests.__getitem__):
            run = build_plugins.__globals__["run"]
            result = build_plugins([first, second])
            self.assertEqual([call.args[2] for call in run.call_args_list[1:]],
                             ["pack", "validate", "pack", "validate", "validate"])
            self.assertEqual([call.args[5] for call in run.call_args_list[1:]],
                             ["windows", "windows", "macos", "macos", "windows"])
            self.assertEqual(run.call_args_list[4].args[-2:], ("--profile", "macos-signed"))
            self.assertEqual(run.call_args_list[0].args, ("node", "scripts/build.mjs"))
            self.assertEqual(len((result / "SHA256SUMS").read_text().splitlines()), 2)

            def fail_last_validation(*args, **kwargs):
                run_plugin(*args, **kwargs)
                if len(args) > 2 and args[2] == "validate" and args[3].name.startswith("two-") and args[5] == "windows":
                    raise ValueError("validation failed")

            run.side_effect = fail_last_validation
            with self.assertRaisesRegex(ValueError, "validation failed"):
                build_plugins([first, second])
            self.assertEqual(list(result.parent.iterdir()), [result])

    def test_dev_build_requires_reviewed_helpers_and_uses_elements_builder(self):
        build_mac = build["build_mac"]
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, {}, clear=True):
            root = Path(temp).resolve()
            with patch.dict(build_mac.__globals__, ROOT=root, OUTPUT=root / "out"), \
                 patch.dict(build_mac.__globals__, mac_build_environment=lambda: {}), \
                 patch("subprocess.run") as run:
                with self.assertRaisesRegex(ValueError, "macos_reviewed_g0_app"):
                    build_mac(None, "0.22.1-dev")
                run.assert_not_called()
                reviewed = root / "Reviewed.app"
                reviewed.mkdir()
                (root / ".uipilot-local.json").write_text('{"macos_reviewed_g0_app":"Reviewed.app"}')
                with patch("shutil.which", return_value=None), self.assertRaisesRegex(ValueError, "CEF"):
                    build_mac(None, "0.22.1-dev")
                run.assert_not_called()
                (root / "cef.tar.bz2").touch()
                (root / "cmake").touch()
                (root / ".uipilot-local.json").write_text(
                    '{"macos_reviewed_g0_app":"Reviewed.app","macos_cef_archive":"cef.tar.bz2","macos_cmake":"cmake"}')
                app = build_mac(None, "0.22.1-dev")
                command = run.call_args.args[0]
                self.assertIn("scripts/build-macos-screenshot-elements.py", command)
                self.assertEqual(command[command.index("--reviewed-g0-app") + 1], reviewed.resolve())
                self.assertEqual(command[command.index("--app-version") + 1], "0.22.1-dev")
                self.assertEqual(command[command.index("--cef-archive") + 1], root / "cef.tar.bz2")
                self.assertEqual(command[command.index("--cmake") + 1], root / "cmake")
                self.assertEqual(app.parent, command[command.index("--output") + 1])
                app = build_mac(None, "0.22.1-test.26.1.2", display_version="0.22.1_test_26.01.02")
                command = run.call_args.args[0]
                self.assertIn("0.22.1_test_26.01.02", app.parent.name)
                self.assertEqual(command[command.index("--app-version") + 1], "0.22.1-test.26.1.2")
                self.assertIn("--cef-archive", command)

                with patch("package.read_json", return_value={"macos_screenshot_packages": "inputs",
                          "macos_cef_archive": "cef.tar.bz2", "macos_cmake": "cmake"}):
                    build_mac(None, "0.22.1-dev")
                command = run.call_args.args[0]
                self.assertEqual(command[command.index("--provider") + 1], root / "inputs/provider")
                self.assertEqual(command[command.index("--hover-preview") + 1], root / "inputs/hover-preview")

    def test_reuse_build_passes_locked_components_without_local_sources(self):
        build_mac = build["build_mac"]
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            directory = root / "downloaded"
            spec = {"files": {"manifest.json": "1" * 64}}
            with patch.dict(build_mac.__globals__, ROOT=root, OUTPUT=root / "out",
                            mac_build_environment=lambda: {},
                            unpack_component=lambda *_: nullcontext((directory, spec))), \
                 patch("subprocess.run") as run:
                build_mac(None, "0.22.1", "reuse")
            args = run.call_args.args[0]
            self.assertEqual(args[args.index("--provider") + 1], directory / "screenshot/provider")
            self.assertEqual(args[args.index("--hover-preview") + 1], directory / "screenshot/hover-preview")
            self.assertEqual(args[args.index("--source-receipt") + 1], spec["files"]["manifest.json"])

    @unittest.skipIf(os.name == "nt", "uses POSIX executable fixtures for the Mac build")
    def test_cached_arm_compiler_after_incompatible_path_compiler(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            cache = home / "Library/Caches/UiPilotBuild"
            (cache / "cargo").mkdir(parents=True)
            native = cache / "toolchain/bin"
            first = home / "bin"
            for directory, host in [(first, "x86_64-apple-darwin"), (native, "aarch64-apple-darwin")]:
                directory.mkdir(parents=True)
                for name, output in [("rustc", f"host: {host}"), ("cargo", "cargo 1.96.1")]:
                    tool = directory / name
                    tool.write_text(f"#!/bin/sh\necho '{output}'\n")
                    tool.chmod(0o755)
            with patch.dict(os.environ, {"HOME": temp, "PATH": str(first),
                                         "CARGO_TARGET_DIR": str(home / "custom-target")}, clear=True):
                env = build["mac_build_environment"]()
                self.assertEqual(env["PATH"].split(os.pathsep)[0], str(native))
                self.assertEqual(env["CARGO_HOME"], str(cache / "cargo"))
                self.assertEqual(env["CARGO_TARGET_DIR"], os.environ["CARGO_TARGET_DIR"])
                self.assertEqual(os.environ["PATH"], str(first))
