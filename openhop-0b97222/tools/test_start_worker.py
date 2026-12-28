"""Offline regressions for starting the background workers (no real tasks, processes or Windows changes)."""

import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "src"))
# Avoid writing the GUI startup log when importing the module.
with patch.object(sys, "argv", [__file__, "--doctor"]):
    import openhop_app as app

EXE = r"C:\Users\Ana\Downloads\openhop.exe"


def task_xml(command: str, arguments: str) -> SimpleNamespace:
    xml = ('<?xml version="1.0" encoding="UTF-16"?>\n<Task><Actions Context="Author"><Exec>\n'
           f"<Command>{command}</Command>\n<Arguments>{arguments}</Arguments>\n</Exec></Actions></Task>\n")
    return SimpleNamespace(returncode=0, stdout=xml, stderr="")


def frozen(exe: str = EXE):
    """Pretend to be the installed exe at `exe`."""
    return (patch.object(app.sys, "frozen", True, create=True), patch.object(app.sys, "executable", exe))


class TestStartWorker(unittest.TestCase):
    def test_late_mutex_does_not_launch_a_second_process(self):
        clock = SimpleNamespace(now=0.0)

        def sleep(seconds):
            clock.now += seconds

        with (
            patch.dict(app._worker_start_until, clear=True),
            patch.object(app, "_is_mutex_held", side_effect=lambda _: clock.now >= 7),
            patch.object(app, "_deploy_scripts_and_shims"),
            patch.object(app, "_task_is_current", return_value=True),
            patch.object(app, "run_hidden", return_value=SimpleNamespace(returncode=0)) as run,
            patch.object(app, "_find_pythonw") as fallback,
            patch.object(app.time, "monotonic", side_effect=lambda: clock.now),
            patch.object(app.time, "sleep", side_effect=sleep),
        ):
            self.assertEqual(app._start_worker("keeper"), (True, "starting"))
            self.assertEqual(app._start_worker("keeper"), (True, "starting"))
            clock.now = 7
            self.assertEqual(app._start_worker("keeper"), (True, "already running"))
            run.assert_called_once()
            fallback.assert_not_called()


class TestSignInTasks(unittest.TestCase):
    """Reports 20261129-0427, 20261129-1747, 20261130-1835 (4.0.3): «background protection and auto-rotate turn
    themselves off». The sign-in tasks ran another program, so Windows "started" them and no worker came up."""

    def test_exe_never_hands_workers_to_a_python_on_the_pc(self):
        f, e = frozen()
        with f, e, patch.object(app.shutil, "which", return_value=r"C:\Python38\pythonw.exe"):
            self.assertIsNone(app._find_pythonw())
            self.assertEqual(app._worker_task_action("guard"), (EXE, "--worker guard"))

    def test_which_tasks_are_current(self):
        f, e = frozen()
        cases = {
            "same exe": (task_xml(EXE.upper(), "--worker  guard"), True),
            "quoted": (task_xml(f'"{EXE}"', "--worker guard"), True),
            "exe moved or deleted": (task_xml(r"C:\Users\Ana\Desktop\openhop (1).exe", "--worker guard"), False),
            "python on the PC": (task_xml(r"C:\Python38\pythonw.exe",
                                          r'"C:\Users\Ana\AppData\Local\openhop\scripts\zen_guard.py"'), False),
            "unreadable path": (task_xml("C:\\Users\\\ufffd\\openhop.exe", "--worker guard"), True),
            "no task": (SimpleNamespace(returncode=1, stdout="", stderr="not found"), None),
        }
        with f, e:
            for label, (answer, expected) in cases.items():
                with self.subTest(label), patch.object(app, "run_hidden", return_value=answer):
                    self.assertIs(app._task_is_current("guard"), expected)

    def test_switching_on_with_a_stale_task_starts_the_worker_from_this_exe(self):
        held = SimpleNamespace(up=False)
        process = MagicMock()
        process.poll.return_value = None

        def popen(cmd, **_):
            held.up = True
            return process

        f, e = frozen()
        with (
            f, e,
            patch.dict(app._worker_start_until, clear=True),
            patch.object(app, "_deploy_scripts_and_shims"),
            patch.object(app, "_is_mutex_held", side_effect=lambda _: held.up),
            patch.object(app, "run_hidden",
                         return_value=task_xml(r"C:\Users\Ana\Desktop\old\openhop.exe", "--worker guard")) as run,
            patch.object(app.subprocess, "Popen", side_effect=popen) as start,
            patch.object(app.time, "sleep"),
        ):
            self.assertEqual(app._start_worker("guard"), (True, "bundled daemon"))
        start.assert_called_once()
        self.assertEqual(start.call_args.args[0], [EXE, "--worker", "guard"])
        self.assertNotIn("/Run", [a for c in run.call_args_list for a in c.args[0]])

    def test_startup_points_stale_tasks_at_this_exe(self):
        api = SimpleNamespace(toggle_autostart=MagicMock(return_value={"ok": True}))
        f, e = frozen()
        with f, e, patch.object(app, "append_log") as log, \
                patch.object(app, "_task_is_current", side_effect=lambda n: n != "guard"):
            app.AvatarControlApi._repair_sign_in_tasks(api)
        api.toggle_autostart.assert_called_once_with(True)
        self.assertIn("guard", log.call_args.args[1])

        api.toggle_autostart.reset_mock()
        with f, e, patch.object(app, "_task_is_current", return_value=True):
            app.AvatarControlApi._repair_sign_in_tasks(api)
        with patch.object(app, "_task_is_current", return_value=False):   # running from source: hands off
            app.AvatarControlApi._repair_sign_in_tasks(api)
        api.toggle_autostart.assert_not_called()

    def test_new_tasks_run_this_exe(self):
        exe = r"C:\Users\O'Brien\openhop.exe"
        f, e = frozen(exe)
        with f, e, patch.object(app, "_deploy_scripts_and_shims"), \
                patch.object(app, "run_hidden", return_value=SimpleNamespace(returncode=0, stderr="")) as run:
            self.assertTrue(app.AvatarControlApi.toggle_autostart(SimpleNamespace(), True)["ok"])
        scripts = [c.args[0][-1] for c in run.call_args_list]
        self.assertEqual(len(scripts), 2)
        self.assertIn("-Execute 'C:\\Users\\O''Brien\\openhop.exe' -Argument '--worker keeper'", scripts[0])
        self.assertIn("-Argument '--worker guard'", scripts[1])
        self.assertNotIn("python", " ".join(scripts).lower())


if __name__ == "__main__":
    unittest.main()
