"""OpenCode Desktop 2.6 is a native app (opencode-desktop.exe, no app.asar). Temp folders and fake processes only."""

import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "src"))
with patch.object(sys, "argv", [__file__, "--doctor"]):
    import openhop_app as app
import desktop_brand
import ouc_common as oc


def put(path: Path) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b"x")
    return path


@unittest.skipUnless(oc.IS_WINDOWS, "Windows folders")
class TestOpenCode26(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.local, self.roaming = self.root / "Local", self.root / "Roaming"
        self.programs = self.local / "Programs"
        self.running: list[Path] = []
        self.registered: list[Path] = []
        for p in (
            patch.object(oc, "LOCAL_APPDATA", self.local),
            patch.object(oc, "_OPENCODE_CANDIDATES", (self.root / "home" / ".opencode" / "bin" / "opencode.exe",)),
            patch.object(oc, "_registered_desktop_dirs", lambda: list(self.registered)),
            patch.object(oc.Path, "home", staticmethod(lambda: self.root / "home")),
            patch.object(oc.shutil, "which", return_value=None),
            patch.dict(oc.os.environ, {"APPDATA": str(self.roaming), "OUC_REAL_BIN": ""}),
            patch("psutil.process_iter", lambda *_a, **_k: [
                SimpleNamespace(pid=100 + i, info={"name": e.name, "exe": str(e)}) for i, e in enumerate(self.running)]),
        ):
            p.start()
            self.addCleanup(p.stop)

    def native(self, folder: Path) -> Path:
        put(folder / "opencode-desktop.dll")
        put(folder / "opencode-cli.exe")
        return put(folder / "opencode-desktop.exe")

    def electron(self, folder: Path) -> Path:
        put(folder / "resources" / "app.asar")
        put(folder / "resources" / "opencode-cli.exe")
        return put(folder / "OpenCode.exe")

    def test_finds_the_native_app(self):
        exe = self.native(self.programs / "ai.opencode.desktop")
        self.assertEqual(oc.find_opencode_desktop(), str(exe))
        self.assertEqual(oc.desktop_kind(exe), "native")

    def test_finds_a_folder_the_user_picked(self):
        exe = self.native(self.root / "D" / "Apps" / "OpenCode")
        self.registered = [exe.parent]
        self.assertEqual(oc.find_opencode_desktop(), str(exe))

    def test_running_window_wins_over_the_usual_folder(self):
        self.native(self.programs / "ai.opencode.desktop")
        other = self.native(self.root / "elsewhere")
        self.running = [other]
        self.assertEqual(oc.find_opencode_desktop(), str(other))

    def test_ignores_the_copy_an_update_keeps_ready(self):
        ready = self.native(self.programs / ".ai.opencode.desktop.prestage-0123456789abcdef")
        self.running = [ready]
        self.assertIsNone(oc.find_opencode_desktop())
        exe = self.electron(self.programs / "ai.opencode.desktop")
        self.assertEqual(oc.find_opencode_desktop(), str(exe))

    def test_electron_builds_still_work(self):
        for folder in ("ai.opencode.desktop", "@opencode-aidesktop", "@opencodedesktop", "OpenCode"):
            with self.subTest(folder=folder), tempfile.TemporaryDirectory() as tmp, \
                    patch.object(oc, "LOCAL_APPDATA", Path(tmp)):
                exe = self.electron(Path(tmp) / "Programs" / folder)
                self.assertEqual(oc.find_opencode_desktop(), str(exe))
                self.assertEqual(oc.desktop_kind(exe), "electron")
                self.assertEqual(desktop_brand.desktop_dir(), exe.parent)

    def test_the_window_is_never_taken_for_the_cli(self):
        window = self.electron(self.programs / "@opencode-aidesktop")
        self.running = [window]
        self.assertEqual(oc.find_opencode_cli(), str(window.parent / "resources" / "opencode-cli.exe"))
        with tempfile.TemporaryDirectory() as tmp, patch.object(oc, "LOCAL_APPDATA", Path(tmp)):
            native = self.native(Path(tmp) / "Programs" / "ai.opencode.desktop")
            self.running = [native]
            self.assertEqual(oc.find_opencode_cli(), str(native.with_name("opencode-cli.exe")))

    def test_finds_the_26_cli_with_nothing_running(self):
        self.native(self.programs / "ai.opencode.desktop")
        put(self.roaming / "ai.opencode.desktop" / "cli" / "2.5.1-x64" / "opencode-cli.exe")
        put(self.roaming / "rune-opencode.stable" / "cli" / "2.6.7-x64-28499b3e75ea" / "opencode-cli.exe")
        newest = put(self.roaming / "rune-opencode.stable" / "cli" / "2.6.10-x64-000000000000" / "opencode-cli.exe")
        put(self.root / "home" / ".opencode" / "bin" / "opencode.exe")   # an older, separate install
        self.assertEqual(oc.find_opencode_cli(), str(newest))

    def old_cli(self) -> Path:
        return put(self.roaming / "ai.opencode.desktop" / "cli" / "2.3.0-x64" / "opencode-cli.exe")

    def test_updated_but_never_opened_uses_the_new_cli(self):
        exe = self.native(self.programs / "ai.opencode.desktop")
        old = self.old_cli()
        put(self.root / "home" / ".opencode" / "bin" / "opencode.exe")
        self.assertEqual(oc.find_opencode_cli(), str(exe.with_name("opencode-cli.exe")))
        self.running = [old]   # the old background service is still up
        self.assertEqual(oc.find_opencode_cli(), str(exe.with_name("opencode-cli.exe")))

    def test_right_after_an_update_the_older_unpacked_cli_is_not_used(self):
        exe = self.native(self.programs / "ai.opencode.desktop")
        exe.with_name("opencode-cli.version").write_text("2.6.10\n", encoding="utf-8")
        cli = self.roaming / "rune-opencode.stable" / "cli"
        put(cli / "2.6.7-x64-28499b3e75ea" / "opencode-cli.exe")
        self.assertEqual(oc.find_opencode_cli(), str(exe.with_name("opencode-cli.exe")))
        same = put(cli / "2.6.10-x64-000000000000" / "opencode-cli.exe")
        self.assertEqual(oc.find_opencode_cli(), str(same))

    def test_25_keeps_using_its_own_cli(self):
        self.electron(self.programs / "@opencode-aidesktop")
        old = self.old_cli()
        self.running = [old]
        self.assertEqual(oc.find_opencode_cli(), str(old))

    def test_extras_never_say_it_is_not_installed(self):
        self.native(self.programs / "ai.opencode.desktop")
        st = desktop_brand.status()
        self.assertTrue(st["installed"] and st["native"])
        self.assertFalse(st["supported"])
        self.assertEqual(desktop_brand.sync(), "skip")
        self.assertFalse(desktop_brand.pending())
        self.assertTrue(desktop_brand.restore_all()[0])
        api = object.__new__(app.AvatarControlApi)
        for res in (api._sync_desktop_brand(True), api._sync_extras(), api._sync_limit_banner()):
            self.assertTrue(res["ok"] and "installed" not in res["message"])

    def _launch(self) -> str:
        started = []
        with patch.object(app, "clear_opencode_free_limit"), patch.object(app, "free_service_port"), \
                patch("ouc_common.is_openhop_off", return_value=False), patch.object(app, "_port_open", return_value=True), \
                patch.object(app.AvatarControlApi, "toggle_desktop_service_proxy"), \
                patch.object(app.os, "startfile", lambda p, arguments="": started.append((p, arguments))):
            res = object.__new__(app.AvatarControlApi).launch_desktop()
        self.assertTrue(res["ok"])
        self.assertTrue(started)
        return started[0]

    def test_opens_each_build_the_right_way(self):
        exe = self.native(self.programs / "ai.opencode.desktop")
        self.assertEqual(self._launch(), (str(exe), ""))
        with tempfile.TemporaryDirectory() as tmp, patch.object(oc, "LOCAL_APPDATA", Path(tmp)):
            exe = self.electron(Path(tmp) / "Programs" / "ai.opencode.desktop")
            path, args = self._launch()
            self.assertEqual(path, str(exe))
            self.assertIn("--proxy-server=http://127.0.0.1:", args)

    def test_closes_and_reopens_the_native_window(self):
        exe = self.native(self.programs / "ai.opencode.desktop")
        self.running = [exe, exe.with_name("opencode-cli.exe")]
        asked = []

        def run(cmd, **_kw):
            asked.append(cmd)
            self.running = [p for p in self.running if p != exe]

        with patch.object(app.subprocess, "run", run), patch("psutil.wait_procs", return_value=([], [])), \
                patch.object(app.AvatarControlApi, "launch_desktop", return_value={"ok": True, "message": ""}) as launch:
            res = object.__new__(app.AvatarControlApi).restart_opencode_desktop()
        self.assertTrue(res["ok"], res)
        launch.assert_called_once()
        self.assertEqual(asked, [["taskkill", "/PID", "100"]])   # only the window, not the background service


@unittest.skipUnless(oc.IS_WINDOWS, "Windows exes")
class TestTakeover(unittest.TestCase):
    """Opening another build of openhop while one is open: the new one stays, unless it's older."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.a, self.b = Path(tmp.name) / "a.exe", Path(tmp.name) / "b.exe"
        self.a.write_bytes(b"one"), self.b.write_bytes(b"two")

    def ask(self, mine: tuple, running: tuple) -> bool:
        versions = {str(self.a): mine, str(self.b): running}
        with patch.object(app, "_exe_version", lambda p: versions[p]):
            return app._replaces(str(self.a), str(self.b))

    def test_a_different_build_takes_over(self):
        self.assertTrue(self.ask((4, 1, 4, 0), (4, 1, 4, 0)))
        self.assertTrue(self.ask((4, 1, 5, 0), (4, 1, 4, 0)))

    def test_an_older_one_or_an_unknown_program_does_not(self):
        self.assertFalse(self.ask((4, 1, 3, 0), (4, 1, 4, 0)))
        self.assertFalse(self.ask((4, 1, 4, 0), ()))

    def test_the_same_exe_only_brings_the_window_back(self):
        self.b.write_bytes(b"one")
        self.assertFalse(self.ask((4, 1, 4, 0), (4, 1, 4, 0)))
        self.assertFalse(app._replaces(str(self.a), str(self.a)))
        self.assertFalse(app._replaces(str(self.a), ""))

    def test_reads_the_version_of_an_exe(self):
        self.assertGreaterEqual(app._exe_version(r"C:\Windows\explorer.exe"), (6, 0, 0, 0))
        self.assertEqual(app._exe_version(str(self.a)), ())


if __name__ == "__main__":
    unittest.main()
