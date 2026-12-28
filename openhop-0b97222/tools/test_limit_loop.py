"""The free-limit loop of Zen Guard: when it counts a used-up address, when it changes between WARP and Tor, and what
it believes about "retry after". Everything is fake: temp LOCALAPPDATA, no network, no WARP, no Tor, no OpenCode.

    python tools\\test_limit_loop.py
"""
from __future__ import annotations

import contextlib
import json
import os
import sqlite3
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

TMP = Path(tempfile.mkdtemp(prefix="openhop-limit-loop-"))
os.environ["LOCALAPPDATA"] = str(TMP)
os.environ["USERPROFILE"] = str(TMP)
os.environ["XDG_DATA_HOME"] = str(TMP)
sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "src"))

import ip_probe  # noqa: E402
import ouc_common  # noqa: E402
import zen_guard as g  # noqa: E402

assert str(g.GUARD_LOG_FILE).startswith(str(TMP)), "must never use the real openhop folder"
g.GUARD_LOG_FILE.parent.mkdir(parents=True, exist_ok=True)

NOON = 1_797_206_400 + 12 * 3600   # 2026-12-14 12:00 UTC


def make_db(rows: list[tuple[float, dict]]) -> Path:
    db = TMP / f"oc-{time.time_ns()}.db"
    con = sqlite3.connect(db)
    con.execute("CREATE TABLE session_message (session_id TEXT, type TEXT, seq INTEGER, time_created INTEGER, data TEXT)")
    for i, (at, data) in enumerate(rows):
        con.execute("INSERT INTO session_message VALUES ('ses_a','assistant',?,?,?)", (i, int(at * 1000), json.dumps(data)))
    con.commit()
    con.close()
    return db


def limit(ms: int) -> dict:
    return {"error": {"type": "provider.free-limit", "retryAfterMs": ms}}


class RetryAfter(unittest.TestCase):
    """OpenCode's "retry after" is a random 60-75 min since 2026-12-14: never shown or waited for as a real time."""

    def test_made_up_wait_is_ignored(self):
        for ms in (3_600_000, 3_601_000, 4_050_000, 4_498_000):
            self.assertEqual(ouc_common.free_limit_wait({"retryAfterMs": ms}), 0.0, ms)

    def test_real_wait_is_kept(self):
        self.assertEqual(ouc_common.free_limit_wait({"retryAfterMs": 90_000}), 90.0)
        self.assertEqual(ouc_common.free_limit_wait({}, {"retryAfterMs": 30_000_000}), 30_000.0)

    def test_nonsense_is_unknown(self):
        for err in (None, {}, {"retryAfterMs": None}, {"retryAfterMs": "soon"}, {"retryAfterMs": -5}):
            self.assertEqual(ouc_common.free_limit_wait(err), 0.0)

    def test_the_app_does_not_promise_the_random_time(self):
        db = make_db([(NOON - 60, limit(3_900_000))])
        with patch.object(g, "opencode_db_path", lambda: db):
            g._back_cache.clear()
            back = g.free_limit_back(NOON)
        midnight = (NOON // 86400 + 1) * 86400
        self.assertEqual(back, {"at": midnight, "to": midnight + 3600})

    def test_ip_test_has_no_time_for_it(self):
        db = make_db([(NOON, limit(3_900_000))])
        with patch.object(ip_probe, "opencode_db_path", lambda: db):
            self.assertEqual(ip_probe._answer("ses_a", 0), (ip_probe.SPENT, 0.0, ""))


class Stop(BaseException):
    """Ends main()'s endless loop (the loop itself catches every Exception)."""


class Loop(unittest.TestCase):
    """main() with a fake clock, a fake opencode.log and a fake connection."""

    def setUp(self):
        self.clock = [float(NOON)]
        self.cfg = {"mode": "warp"}
        self.log = TMP / "opencode.log"
        self.log.write_text("", encoding="utf-8")
        self.rotations: list[str] = []
        self.resumed: list[list[str]] = []
        self.answers: list[str] = []
        self.state = g._default_state(0)
        self.warp = "warp-cli"
        self.ticks: dict[int, object] = {}
        g.GUARD_LOG_FILE.unlink(missing_ok=True)

    def wall(self, sid="ses_a", ago=0.0):
        at = time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(self.clock[0] - ago))
        with self.log.open("a", encoding="utf-8") as fh:
            fh.write(f'timestamp={at}.000Z level=ERROR message="Failed" cause="AI.Error: Free usage limit reached" '
                     f"sessionID={sid}\n")

    def rotate(self, state, warp_bin, mode, fresh, resume):
        """Every new address takes 20 s; the test chat answers what the test says."""
        self.assertTrue(mode != "warp" or warp_bin)
        self.rotations.append(mode)
        state["last_hop"] = int(self.clock[0])
        self.clock[0] += 20
        state["last_ok_hop"] = self.clock[0]
        state["hops"] = int(state.get("hops", 0) or 0) + 1
        g._dispatch_auto_resume(state)

    def switch_to_tor(self, wait=False, auto_until=0.0):
        self.cfg.update(mode="tor", auto_tor_until=auto_until)
        return True, "ok"

    def set_config(self, mode, *_a, **_k):
        self.cfg.clear()
        self.cfg["mode"] = mode

    def run_loop(self, ticks: int):
        import auto_resume
        import proxy_chain
        n = [0]

        def sleep(s):
            self.clock[0] += s
            if s == g.POLL_SECONDS:
                n[0] += 1
                if n[0] > ticks:
                    raise Stop
                act = self.ticks.get(n[0])
                if act:
                    act()

        def resume(sids):
            self.resumed.append(list(sids or []))
            return True, "ok"

        fakes = [
            patch.object(g.time, "sleep", sleep),
            patch.object(g.time, "time", lambda: self.clock[0]),
            patch.object(g, "OPENCODE_LOG_FILE", self.log),
            patch.object(g, "acquire_mutex", lambda _n: object()),
            patch.object(g, "find_warp_cli", lambda: self.warp),
            patch.object(g, "_load_state", lambda: self.state),
            patch.object(g, "_rescue_stuck_at_start", lambda *a, **k: None),
            patch.object(g, "_rotate_connection", self.rotate),
            patch.object(g, "_test_ip_first", lambda *_a: self.answers.pop(0) if self.answers else "spent"),
            patch.object(g, "_tor_available", lambda: (True, "")),
            patch.object(g, "_maintenance_block", lambda: False),
            patch.object(g, "_turbo_check_current", lambda *a: False),
            patch.object(g, "_stale_chats", lambda *a, **k: set()),
            patch.object(g, "_archived_chats", lambda *a, **k: set()),
            patch.object(g, "_usage", lambda *a, **k: None),
            patch.object(g, "_usage_send", lambda: None),
            patch.object(g, "bump_egress_epoch", lambda: None),
            patch.object(g.turbo, "refresh_feed", lambda *a, **k: None),
            patch.object(g.pacing, "next_address_at", lambda *a, **k: 0),
            patch.object(proxy_chain, "get_egress_config", lambda: dict(self.cfg)),
            patch.object(proxy_chain, "set_egress_config", self.set_config),
            patch.object(proxy_chain, "switch_to_tor", self.switch_to_tor),
            patch.object(auto_resume, "is_auto_resume_enabled", lambda: True),
            patch.object(auto_resume, "clear_opencode_free_limit", lambda: None),
            patch.object(auto_resume, "resume_active_session", resume),
            patch.object(ouc_common, "is_openhop_off", lambda: False),
        ]
        with contextlib.ExitStack() as stack:
            for fake in fakes:
                stack.enter_context(fake)
            with self.assertRaises(Stop):
                g.main()
        return g.GUARD_LOG_FILE.read_text(encoding="utf-8")

    def runs(self) -> list[tuple[str, int]]:
        out: list[tuple[str, int]] = []
        for mode in self.rotations:
            if out and out[-1][0] == mode:
                out[-1] = (mode, out[-1][1] + 1)
            else:
                out.append((mode, 1))
        return out

    def test_used_up_tor_goes_back_to_warp(self):
        self.ticks[1] = self.wall
        log = self.run_loop(120)
        runs = self.runs()
        self.assertEqual([m for m, _ in runs[:3]], ["warp", "tor", "warp"], runs)
        self.assertEqual(runs[1][1], g.TOR_AUTO_TRIES, runs)
        self.assertEqual(self.cfg["mode"], "warp")
        self.assertIn("goes back to WARP", log)
        self.assertNotIn("guard error", log)

    def test_the_first_good_warp_address_after_tor_gets_continue(self):
        self.ticks[1] = self.wall
        self.answers = ["spent"] * (g.TOR_EARLY_AT + g.TOR_AUTO_TRIES) + ["works"]
        self.run_loop(80)
        self.assertEqual(self.resumed, [["ses_a"]])
        self.assertEqual(self.rotations[-1], "warp")

    def test_tor_picked_by_the_user_is_kept(self):
        self.cfg["mode"] = "tor"
        self.ticks[1] = self.wall
        self.run_loop(80)
        self.assertEqual(self.cfg["mode"], "tor")
        self.assertEqual(set(self.rotations), {"tor"})

    def test_failed_tor_exits_do_not_count_for_warp(self):
        # Nine used-up Tor exits in a row, then the user picks WARP: its first used-up address isn't the tenth.
        self.cfg["mode"] = "tor"

        def user_picks_warp():
            self.cfg["mode"] = "warp"
            self.state.update(failed_hops=9, last_hop=int(self.clock[0]) - 20, last_ok_hop=self.clock[0] - 20)
            self.wall()

        self.state["failed_kind"] = "tor"
        self.ticks[3] = user_picks_warp
        self.answers = ["works"]
        self.run_loop(8)
        self.assertEqual(self.cfg["mode"], "warp")
        self.assertEqual(self.rotations, ["warp"])

    def test_limit_from_before_the_new_address_does_not_drop_it(self):
        self.ticks[1] = self.wall
        self.answers = ["works", "works"]
        # Another chat's error, written 15 s before the new address was ready, is read after it.
        self.ticks[2] = lambda: self.wall("ses_b", ago=self.clock[0] - float(self.state["last_ok_hop"]) + 15)
        log = self.run_loop(12)
        self.assertEqual(self.rotations, ["warp"])
        self.assertEqual(self.resumed, [["ses_a"], ["ses_b"]])
        self.assertNotIn("limit came back", log)

    def test_limit_after_the_new_address_still_counts(self):
        self.ticks[1] = self.wall
        self.answers = ["unknown", "works"]
        self.ticks[2] = self.wall
        log = self.run_loop(8)
        self.assertEqual(self.rotations, ["warp", "warp"])
        self.assertIn("failed attempt 1", log)

    def test_no_negative_ages_after_a_long_rotation(self):
        self.state.update(backoff_until=NOON + 5, failed_hops=15, pending={"ses_a": NOON})
        real = self.rotate

        def rotate_and_wall(state, *a):
            real(state, *a)
            self.clock[0] += 5
            self.wall()   # the new address hits the limit while openhop is still in the same step

        self.answers = ["unknown", "works"]
        self.rotate = rotate_and_wall
        log = self.run_loop(3)
        self.assertIn("limit came back", log)
        self.assertNotIn("limit came back -", log)

    def test_warp_installed_while_openhop_runs(self):
        self.warp = None
        self.answers = ["works"]
        self.ticks[2] = lambda: (setattr(self, "warp", "warp-cli"), self.wall())
        self.run_loop(4)
        self.assertEqual(self.rotations, ["warp"])


class RefusedChat(Loop):
    """The test chat gets an answer on the new address and the user's chat gets the limit seconds later."""

    def refuse(self, still_answers: bool, chat_answers=(5,), ticks=40):
        """ses_a hits the limit again after each 'continue'. Returns the guard's log."""
        self.checks = 0
        counts = list(chat_answers)
        rotate = self.rotate

        def rotate_then_refuse(*a):
            rotate(*a)
            if self.resumed and "ses_a" in self.resumed[-1]:
                self.clock[0] += 3
                self.wall()

        def check_ip(_model, ip="", **_k):
            self.checks += 1
            return ("works", "it answered") if still_answers else ("spent", "used up")

        self.rotate = rotate_then_refuse
        self.answers = ["works"] * 30
        self.ticks[1] = self.wall
        g._refused_logged.clear()
        with patch.object(ip_probe, "check_ip", check_ip), \
                patch.object(g, "_answers", lambda _s: counts.pop(0) if len(counts) > 1 else counts[0]):
            return self.run_loop(ticks)

    def test_stops_after_a_second_working_address(self):
        log = self.refuse(still_answers=True)
        self.assertEqual(self.rotations, ["warp", "warp"])
        self.assertNotIn("limit came back", log)
        self.assertEqual(log.count("OpenCode refuses chat"), 1)
        self.assertEqual(list(g.held_chats(self.state, self.clock[0])), ["ses_a"])
        self.assertEqual(self.state["pending"], {})

    def test_a_chat_that_never_got_an_answer_stops_at_once(self):
        self.refuse(still_answers=True, chat_answers=(0,))
        self.assertEqual(self.rotations, ["warp"])

    def test_a_used_up_address_is_still_changed(self):
        log = self.refuse(still_answers=False, ticks=6)
        self.assertGreater(len(self.rotations), 2)
        self.assertIn("limit came back", log)
        self.assertEqual(g.held_chats(self.state, self.clock[0]), {})

    def test_an_answer_in_between_starts_the_count_again(self):
        self.refuse(still_answers=True, chat_answers=(5, 6, 6))
        self.assertEqual(self.rotations, ["warp"] * 3)

    def test_other_chats_still_get_a_new_address(self):
        self.state["refused"] = {"ses_a": {"at": NOON, "tries": 2, "answers": 5, "held": True}}
        self.answers = ["works"]
        self.ticks[1] = lambda: self.wall("ses_b")
        self.run_loop(5)
        self.assertEqual((self.rotations, self.resumed), (["warp"], [["ses_b"]]))

    def custom(self, answers: int, refusals: int, test_chat: bool = True):
        """The user's own proxy: the limit comes back in ses_a that many times, right after a new connection."""
        state, rotated = {**g._default_state(), "last_ok_hop": NOON}, []
        g._refused_logged.clear()
        with patch.object(g, "_egress_mode", lambda: "custom"), patch.object(g, "_test_ip_first_enabled", lambda: True), \
                patch.object(g, "_address_still_answers", lambda *_a: test_chat), patch.object(g, "_answers", lambda _s: answers), \
                patch.object(g, "_rotate", lambda *_a: rotated.append(1)), patch.object(g, "_save_state", lambda _s: None), \
                patch.object(g.time, "time", lambda: NOON + 20):
            handled = [g._chat_refused(state, None, NOON + 20, ["ses_a"]) for _ in range(refusals)]
        return handled, len(rotated), list(g.held_chats(state, NOON + 20))

    def test_own_proxy_stops_at_the_third(self):
        self.assertEqual(self.custom(5, 2), ([True, True], 2, []))
        self.assertEqual(self.custom(5, 3), ([True] * 3, 2, ["ses_a"]))

    def test_own_proxy_a_new_chat_gets_the_same_tries(self):
        self.assertEqual(self.custom(0, 1), ([True], 1, []))

    def test_own_proxy_a_used_up_address_is_not_the_chats_fault(self):
        self.assertEqual(self.custom(5, 4, test_chat=False), ([False] * 4, 0, []))

    def test_a_refused_chat_is_forgotten_the_next_day(self):
        self.state["refused"] = {"ses_a": {"at": NOON - 25 * 3600, "tries": 2, "answers": 5, "held": True}}
        self.assertEqual(g.held_chats(self.state, NOON), {})


class Blame(unittest.TestCase):
    """Only used-up addresses go on this PC's list and on the list shared with everyone."""

    def change(self, mode: str, **state):
        shared = []
        st = {**g._default_state(), "last_ok_hop": 100.5, **state}
        with patch.object(g, "_turbo_report", lambda m, a: shared.append(a)), \
                patch.object(g, "_turbo_sync", lambda _m: None), \
                patch.object(g, "get_egress_v6", lambda timeout=8.0: "2a09:bac5:1:1::1"), \
                patch.object(g, "hop_once", lambda _b: "2a09:bac5:2:2::1"), \
                patch.object(g, "trace_via_socks", lambda *a: {"ip": "185.220.101.1"}), \
                patch("tor_manager.get_active_tor_target", lambda: ("127.0.0.1", 9050)), \
                patch("tor_manager.rotate_tor_circuit", lambda: (True, "ok")), \
                patch.object(g, "warp_service_state", lambda: "running"), \
                patch.object(g, "keeper_pause_ctx", lambda *a, **k: contextlib.nullcontext()), \
                patch.object(g, "bump_egress_epoch", lambda: None), \
                patch.object(g, "_count_new_ip", lambda *a: None), \
                patch.object(g, "_dispatch_auto_resume", lambda _s: None), \
                patch.object(g.time, "sleep", lambda _s: None):
            g._rotate_connection(st, "warp-cli", mode, False, True)
        return shared, st["blacklist"]

    def test_a_used_up_address_is_shared(self):
        for mode in ("warp", "tor"):
            shared, listed = self.change(mode)
            self.assertEqual((len(shared), len(listed)), (1, 1), mode)

    def test_a_working_address_is_not(self):
        for mode in ("warp", "tor"):
            self.assertEqual(self.change(mode, address_ok_hop=100.5), ([], []), mode)

    def test_only_that_address(self):
        self.assertEqual(len(self.change("warp", address_ok_hop=50.0)[0]), 1)


class NoWarp(unittest.TestCase):
    """WARP can't connect: a few tries, then wait and say why (not "changing the connection" for hours)."""

    def rotate(self, hops, service="running", pending=True):
        state = g._default_state(0)
        if pending:
            state["pending"] = {"ses_a": 1}
        calls = []

        def hop(_bin):
            calls.append(1)
            return hops.pop(0) if hops else ""

        g.GUARD_LOG_FILE.unlink(missing_ok=True)
        with contextlib.ExitStack() as st:
            for name, fake in (("hop_once", hop), ("warp_service_state", lambda: service),
                               ("get_egress_v6", lambda **k: ""), ("get_warp_local_v6", lambda: ""),
                               ("warp_path_leaking", lambda **k: False), ("_turbo_report", lambda *a: None),
                               ("_turbo_listed", lambda *a: False), ("_dispatch_auto_resume", lambda s: None),
                               ("keeper_pause_ctx", lambda *a, **k: contextlib.nullcontext()),
                               ("_usage", lambda *a, **k: None)):
                st.enter_context(patch.object(g, name, fake))
            g._rotate_connection(state, "warp-cli", "warp", False, True)
        return state, len(calls), g.GUARD_LOG_FILE.read_text(encoding="utf-8")

    def test_never_connects(self):
        state, calls, log = self.rotate([])
        self.assertEqual(calls, g.WARP_FAIL_MAX)
        self.assertTrue(state["warp_down_at"])
        self.assertGreater(state["next_address_at"], time.time() + 60)
        self.assertNotIn("everything blacklisted", log)

    def test_nobody_waiting_no_retry(self):
        state, _, _ = self.rotate([], pending=False)
        self.assertNotIn("next_address_at", state)

    def test_connects_at_the_second_try(self):
        state, calls, _ = self.rotate(["", "2a09:bac5:1:2::1"])
        self.assertEqual((calls, state["current"]), (2, "2a09:bac5:1:2::1"))
        self.assertNotIn("warp_down_at", state)

    def test_service_off_is_not_even_tried(self):
        for service in ("stopped", "disabled"):
            state, calls, log = self.rotate([], service=service)
            self.assertEqual(calls, 0)
            self.assertIn(f"service is {service}", log)
            self.assertTrue(state["warp_down_at"])


if __name__ == "__main__":
    unittest.main(verbosity=1)
