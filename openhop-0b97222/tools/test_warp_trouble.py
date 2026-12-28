"""WARP that can't connect: its Windows service is off, another program has its port, or it just never connects.
Fake service, fake warp-cli: nothing on this PC is asked or changed.

    python tools\\test_warp_trouble.py
"""
from __future__ import annotations

import os
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

TMP = Path(tempfile.mkdtemp(prefix="openhop-warp-trouble-"))
os.environ["LOCALAPPDATA"] = str(TMP)
os.environ["USERPROFILE"] = str(TMP)
sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "src"))

import openhop_app as app  # noqa: E402
import ouc_common as common  # noqa: E402
import warp_keeper as keeper  # noqa: E402

assert str(common.GUARD_STATE_FILE).startswith(str(TMP)), "must never use the real openhop folder"

PORT_TAKEN = ("Status update: Unable\nReason: Another process is bound to the proxy port. "
              "Suspected Processes: [sing-box.exe]")


class Service(unittest.TestCase):
    def state(self, status, start="automatic"):
        info = SimpleNamespace(status=lambda: status, start_type=lambda: start)
        with patch("psutil.win_service_get", return_value=info, create=True), patch.object(common, "IS_WINDOWS", True):
            return common.warp_service_state()

    def test_states(self):
        self.assertEqual(self.state("running"), "running")
        self.assertEqual(self.state("start_pending"), "running")
        self.assertEqual(self.state("stopped"), "stopped")
        self.assertEqual(self.state("stopped", "disabled"), "disabled")

    def test_unknown_is_never_a_problem(self):
        with patch("psutil.win_service_get", side_effect=RuntimeError, create=True), \
                patch.object(common, "IS_WINDOWS", True):
            self.assertEqual(common.warp_service_state(), "")
        with patch.object(common, "IS_WINDOWS", False):
            self.assertEqual(common.warp_service_state(), "")

    def test_port_taken(self):
        self.assertEqual(common.warp_port_taken_by(PORT_TAKEN), "sing-box.exe")
        self.assertEqual(common.warp_port_taken_by("Status update: Connecting"), "")
        self.assertEqual(common.warp_port_taken_by("another process is bound to the proxy port."), "?")


class Panel(unittest.TestCase):
    def setUp(self):
        self.api = object.__new__(app.AvatarControlApi)
        self.api._incident_lock = threading.Lock()
        self.api._incident = {}
        self.api._startup_note = None
        self.api._stuck_chats = Mock(return_value=[])
        self.api._failed_continues = Mock(return_value={})
        self.enterContext(patch.object(app, "_opencode_service_failed", return_value=False))
        self.enterContext(patch("notices.blocked", return_value=False))
        self.enterContext(patch.object(app, "_recent_wall_times", return_value=[time.time() - 20]))

    def health(self, connected=False, mode="warp", egress=None, **kw):
        return self.api._build_health(
            warp_installed=True, warp_connected=connected, rotating=True, spacing=True,
            egress={"mode": mode, "tor_active": True, **(egress or {})}, keeper_running=True, guard_running=True,
            proxy_listening=True, svc_wired=True, installed=True, recent_errors=[], probe={"code": "ok", "ok": True}, **kw)

    def fixes(self, h):
        return [i["fix"] for i in h["issues"]]

    def test_service_off_wins_over_changing_the_connection(self):
        for service in ("stopped", "disabled"):
            h = self.health(warp_service=service)
            self.assertEqual(h["status"], "bad", h)
            self.assertIn("start_warp_service", self.fixes(h))

    def test_never_connects_offers_tor(self):
        h = self.health(warp_service="running", warp_cant_connect=True)
        self.assertEqual(h["status"], "bad", h)
        self.assertIn("use_tor", self.fixes(h))

    def test_port_taken_names_the_program(self):
        h = self.health(warp_service="running", warp_cant_connect=True, warp_port_taken="sing-box.exe")
        self.assertTrue(any("sing-box.exe" in i["detail"] for i in h["issues"]), h["issues"])

    def test_normal_change_is_unchanged(self):
        self.assertEqual(self.health(warp_service="running")["status"], "busy")
        self.assertEqual(self.health(connected=True, warp_cant_connect=True)["status"], "busy")

    def test_other_connections_do_not_care_about_warp(self):
        h = self.health(mode="tor", warp_service="disabled", warp_cant_connect=True)
        self.assertNotIn("start_warp_service", self.fixes(h))

    def test_a_refused_chat_is_not_changing_the_connection(self):
        now = time.time()
        with patch.object(app.time, "time", lambda: now):
            h = self.api._build_health(
                warp_installed=True, warp_connected=True, rotating=False, spacing=False, egress={"mode": "warp"},
                keeper_running=True, guard_running=True, proxy_listening=True, svc_wired=True, installed=True,
                recent_errors=[], probe={"code": "ok", "ok": True}, warp_service="running", last_hop=int(now) - 30,
                refused_chats={"ses_a": now - 10})
        self.assertEqual(h["status"], "warn", h)
        self.assertRegex(h["sub"], "new chat|chat nuevo")
        self.assertNotIn("rescue_stuck", self.fixes(h))

    def test_long_hunt_says_so(self):
        self.api._incident = {"phase": "fixing", "id": 1, "since": time.time() - 900, "tried": 20}
        h = self.health(connected=True)
        self.assertEqual(h["incident"]["tried"], 20)   # shown next to the blocks
        self.assertNotIn("WARP", h["sub"])
        self.assertIn("WARP", self.health(mode="tor")["sub"])

    def test_trouble_is_only_asked_while_down(self):
        with patch.object(app, "warp_service_state") as service, patch.object(app, "run_warp") as cli:
            self.assertEqual(self.api._warp_trouble("warp-cli", True, {}), {})
            self.assertEqual(self.api._warp_trouble(None, False, {}), {})
            service.assert_not_called()
            service.return_value = "running"
            self.assertEqual(self.api._warp_trouble("warp-cli", False, {}), {"warp_service": "running"})
            cli.assert_not_called()
            cli.return_value = (0, PORT_TAKEN)
            got = self.api._warp_trouble("warp-cli", False, {"warp_down_at": time.time() - 30})
        self.assertEqual(got["warp_port_taken"], "sing-box.exe")


class TurnOn(unittest.TestCase):
    def run_fix(self, states, admin=False, answer=42):
        api = object.__new__(app.AvatarControlApi)
        api.warp_connect = Mock(return_value={"ok": True, "message": "connected"})
        shell = Mock(return_value=answer)
        fake = SimpleNamespace(windll=SimpleNamespace(shell32=SimpleNamespace(ShellExecuteW=shell)))
        with patch.object(app, "warp_service_state", side_effect=lambda: states.pop(0) if len(states) > 1 else states[0]), \
                patch.object(app, "is_admin", return_value=admin), patch.object(app, "ctypes", fake), \
                patch.object(app, "run_hidden") as direct, patch.object(app.time, "sleep"):
            res = api.fix_issue("start_warp_service")
        return res, shell, direct, api.warp_connect

    def test_asks_windows_then_connects(self):
        res, shell, direct, connect = self.run_fix(["disabled", "stopped", "running"])
        self.assertTrue(res["ok"])
        self.assertEqual(shell.call_args.args[1:3], ("runas", "cmd.exe"))
        self.assertIn("sc start CloudflareWARP", shell.call_args.args[3])
        direct.assert_not_called()
        connect.assert_called_once()

    def test_permission_refused(self):
        res, _, _, connect = self.run_fix(["disabled"], answer=5)
        self.assertFalse(res["ok"])
        connect.assert_not_called()

    def test_service_does_not_start(self):
        res, _, _, connect = self.run_fix(["disabled"])
        self.assertFalse(res["ok"])
        connect.assert_not_called()

    def test_already_admin_needs_no_prompt(self):
        res, shell, direct, _ = self.run_fix(["stopped", "running"], admin=True)
        self.assertTrue(res["ok"])
        shell.assert_not_called()
        direct.assert_called_once()

    def test_already_running_only_connects(self):
        res, shell, direct, _ = self.run_fix(["running"])
        self.assertTrue(res["ok"])
        shell.assert_not_called()
        direct.assert_not_called()


class Keeper(unittest.TestCase):
    def ticks(self, seconds, connected=False, service="running", fixed_at=None):
        clock = [1_800_000_000.0]
        start, tries, log = clock[0], [], []

        def ensure(_bin):
            tries.append(clock[0] - start)
            clock[0] += 20
            return fixed_at is not None and clock[0] - start >= fixed_at

        keeper._repair.update(fails=0, next=0.0, service="")
        with patch.object(keeper, "warp_status", lambda _b: (connected, "", "")), \
                patch.object(keeper, "warp_service_state", lambda: service), \
                patch.object(keeper, "ensure_connected", ensure), \
                patch.object(keeper, "is_keeper_paused", lambda: False), \
                patch.object(keeper, "append_log", lambda _f, m: log.append(m)), \
                patch.object(keeper.time, "time", lambda: clock[0]):
            while clock[0] - start < seconds:
                keeper.keep_warp_up("warp-cli")
                clock[0] += keeper.TICK_SECONDS
        return tries, log

    def test_connected_is_never_touched(self):
        self.assertEqual(self.ticks(3600, connected=True)[0], [])

    def test_gives_warp_time_when_it_does_not_connect(self):
        tries, _ = self.ticks(3600)
        self.assertLessEqual(len(tries), 16, "it used to be one every tick (about 55 in an hour)")
        self.assertGreaterEqual(len(tries), 9, "but it never stops trying")
        self.assertLess(tries[2], 200, "the first ones are as quick as before")

    def test_starts_again_after_it_works(self):
        self.ticks(600, fixed_at=300)
        self.assertEqual(keeper._repair["fails"], 0)

    def test_service_off_says_it_once(self):
        tries, log = self.ticks(3600, service="disabled")
        self.assertEqual((tries, len(log)), ([], 1))


if __name__ == "__main__":
    unittest.main(verbosity=1)
