"""The IP search the user can stop: the guard's long pause, the app's panel and the "it's back" notice.
Run: python tools\\test_stop_search.py   (temp folder, no network)"""
import os
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

TMP = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
os.environ["LOCALAPPDATA"] = TMP.name
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

import openhop_app as app  # noqa: E402
import openhop_tray as tray  # noqa: E402
import zen_guard as zg  # noqa: E402


class Guard(unittest.TestCase):
    def setUp(self):
        self.now = int(time.time())
        self.state = zg._default_state()
        self.state["pending"] = {"ses_aaaaaaaa": self.now}
        zg.STOP_SEARCH_FILE.parent.mkdir(parents=True, exist_ok=True)

    def stop(self, back):
        zg.STOP_SEARCH_FILE.write_text("1", encoding="utf-8")
        with patch.object(zg, "free_limit_back", return_value=back):
            zg._stop_search(self.state, self.now)

    def test_waits_until_the_limit_ends_and_then_tries_once(self):
        self.state.update(next_address_at=self.now, auto_tor_wanted=self.now)
        self.stop({"at": self.now + 7200, "to": 0})
        self.assertEqual(self.state["backoff_until"], self.now + 7260)
        self.assertEqual(self.state["search_off"], self.now + 7260)
        self.assertNotIn("next_address_at", self.state)
        self.assertNotIn("auto_tor_wanted", self.state)
        self.assertFalse(zg.STOP_SEARCH_FILE.exists())
        with patch.object(zg, "_rotate") as rotate:
            zg._end_pause(self.state, "warp", self.now + 3600)
            zg._retry_waiting_address(self.state, "warp", self.now + 3600)
            rotate.assert_not_called()
            self.assertTrue(zg._end_pause(self.state, "warp", self.now + 7260))
            rotate.assert_called_once()

    def test_a_new_limit_meanwhile_changes_nothing(self):
        self.stop({"at": self.now + 7200, "to": 0})
        self.assertTrue(zg._note_wall(self.state, self.now + 60))
        self.assertEqual(self.state["backoff_until"], self.now + 7260)
        self.assertFalse(zg._auto_tor(self.state, "warp", self.now + 60, ["ses_aaaaaaaa"]))

    def test_already_inside_the_daily_window(self):
        self.stop({"at": self.now, "to": self.now + 1800})
        self.assertEqual(self.state["backoff_until"], self.now + 1800)


class Panel(unittest.TestCase):
    def health(self, **kw):
        api = app.AvatarControlApi.__new__(app.AvatarControlApi)
        api._incident, api._incident_lock = {}, __import__("threading").Lock()
        api._startup_note = None
        args = dict(warp_installed=True, warp_connected=True, rotating=False, spacing=False,
                    egress={"mode": "warp"}, keeper_running=True, guard_running=True, proxy_listening=True,
                    svc_wired=True, installed=True, recent_errors=[], last_hop=0, probe={"ok": True},
                    desktop_installed=True, cli_installed=False, path_wired=True)
        args.update(kw)
        with patch.object(app, "_recent_wall_times", return_value=self.walls), \
                patch.object(api, "_failed_continues", return_value={}), patch.object(api, "_stuck_chats", return_value=[]):
            return api._build_health(**args)

    def setUp(self):
        self.now = int(time.time())
        self.walls = [self.now - 5]

    def test_searching_says_what_comes_next(self):
        h = self.health(guard_hops_max=6)
        self.assertEqual((h["incident"]["phase"], h["incident"]["max"], h["incident"]["next"]), ("fixing", 6, "tor"))
        self.assertTrue(h["incident"]["back_at"])
        self.assertEqual(self.health(tor_rest=self.now + 600)["incident"]["next"], "")

    def test_stopped_by_the_user_is_not_a_problem(self):
        until = self.now + 3600
        h = self.health(guard_backoff=until, search_off=until)
        self.assertEqual(h["incident"]["stopped"], until)
        self.assertEqual(h["issues"], [])
        h = self.health(guard_backoff=until, search_off=self.now - 50)   # an ordinary pause later on
        self.assertEqual(h["incident"]["stopped"], 0)
        self.assertEqual(len(h["issues"]), 1)


class Notice(unittest.TestCase):
    def test_told_only_when_the_time_comes(self):
        t = tray.Tray.__new__(tray.Tray)
        t._inc_seen, t._custom_retry_seen, said = (1, "paused"), None, []
        t.notify = lambda kind, title, *a, **k: said.append(title)
        until = int(time.time()) + 100
        paused = {"id": 1, "phase": "paused", "stopped": until}
        t._incident_notices(paused, True)
        t._incident_notices({"id": 1, "phase": "fixing"}, True)   # "Keep looking" before the time
        self.assertEqual(said, [])
        t._incident_notices(paused, True)
        with patch.object(tray.time, "time", return_value=until + 5):
            t._incident_notices({"id": 1, "phase": "none"}, False)
        self.assertEqual(len(said), 1)


if __name__ == "__main__":
    unittest.main()
