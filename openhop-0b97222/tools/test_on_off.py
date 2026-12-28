"""The on/off switch: what the window and the tray menu say right after using it.
Temp LOCALAPPDATA; no worker is started or stopped.

    python tools\\test_on_off.py
"""
from __future__ import annotations

import os
import re
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest.mock import patch

TMP = Path(tempfile.mkdtemp(prefix="openhop-on-off-"))
os.environ["LOCALAPPDATA"] = str(TMP)
os.environ["USERPROFILE"] = str(TMP)
SRC = Path(__file__).resolve().parent.parent / "src"
sys.path.insert(0, str(SRC))

import openhop_app as app  # noqa: E402
import openhop_tray as tray  # noqa: E402
import ouc_common as common  # noqa: E402

assert str(common.OFF_FILE).startswith(str(TMP)), "must never use the real openhop folder"
UI = (SRC / "ui" / "index.html").read_text(encoding="utf-8")


def fake_state(api) -> dict:
    off = common.is_openhop_off()
    state = {"off": off, "health": {"status": "off", "title": "openhop is off"} if off
             else {"status": "ok", "title": "Everything is working"}}
    api._state_cache = (time.time(), state)
    return state


class TrayMenu(unittest.TestCase):
    def setUp(self):
        common.OFF_FILE.parent.mkdir(parents=True, exist_ok=True)
        common.OFF_FILE.unlink(missing_ok=True)
        self.api = object.__new__(app.AvatarControlApi)
        self.api._state_lock = threading.Lock()
        self.api._state_cache = None
        self.enterContext(patch.object(app.AvatarControlApi, "get_state", fake_state))
        self.tray = object.__new__(tray.Tray)
        self.tray.api = self.api
        self.tray.status = "ok"

    def test_turned_on_a_moment_ago(self):
        common.OFF_FILE.write_text("{}", encoding="utf-8")
        self.assertEqual(self.tray.menu_state()["status"], "off")
        common.OFF_FILE.unlink()
        now = self.tray.menu_state()
        self.assertEqual((now["status"], now["title"], now["off"]), ("ok", "Everything is working", False))

    def test_turned_off_a_moment_ago(self):
        self.assertEqual(self.tray.menu_state()["status"], "ok")
        common.OFF_FILE.write_text("{}", encoding="utf-8")
        now = self.tray.menu_state()
        self.assertEqual((now["status"], now["title"]), ("off", "openhop is off"))

    def test_the_switch_forgets_the_old_state(self):
        self.api._action_lock = threading.Lock()
        fake_state(self.api)
        self.assertTrue(self.api.set_openhop_on(True)["ok"])   # already on: nothing is started
        self.assertIsNone(self.api._state_cache)


class Window(unittest.TestCase):
    """A missing element makes the panel stop halfway through an update: the button changes and the text doesn't."""

    def test_every_element_the_code_uses_exists(self):
        ids = set(re.findall(r'\bid="([\w-]+)"', UI)) | set(re.findall(r'\.id = "([\w-]+)"', UI))
        used = set(re.findall(r'\$\("([\w-]+)"\)\.(?:textContent|classList|disabled|hidden|value|onclick)', UI))
        self.assertEqual(sorted(used - ids), [])

    def test_the_switch_never_gets_a_text_inside(self):
        self.assertIsNone(re.search(r'runAction\("masterSwitch",[^;]*master\.busy', UI))


if __name__ == "__main__":
    unittest.main(verbosity=1)
