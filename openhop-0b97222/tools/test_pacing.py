"""Offline tests for the spacing of new shared addresses (src/pacing.py). All state lives in a temp folder."""

from __future__ import annotations

import sys
import tempfile
import unittest
from contextlib import ExitStack
from datetime import datetime, timezone
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

import pacing

NOW = int(datetime(2026, 11, 24, 12, tzinfo=timezone.utc).timestamp())


class PaceTests(unittest.TestCase):
    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="openhop-pacing-")))
        stack.enter_context(patch.object(pacing, "PACING_FILE", tmp / "pacing.db"))
        stack.enter_context(patch.object(pacing, "DEST_DIR", tmp))
        self.clock = stack.enter_context(patch.object(pacing.time, "time", return_value=NOW))

    def worked(self, n, start):
        for i in range(n):
            pacing.note_working(start + i)

    def test_light_use_never_waits(self):
        self.worked(19, NOW - 3000)
        self.assertEqual(pacing.next_address_at("warp"), 0)

    def test_steps_space_out_the_next_address(self):
        self.worked(20, NOW - 100)                 # last one 81 s ago
        self.assertEqual(pacing.next_address_at("warp"), NOW - 81 + 300)
        self.worked(10, NOW - 50)                  # 30 now
        self.assertEqual(pacing.next_address_at("tor"), NOW - 41 + 900)
        self.worked(20, NOW - 20)                  # 50 now
        self.assertEqual(pacing.next_address_at("clean"), NOW - 1 + 2400)
        self.clock.return_value = NOW + 2400
        self.assertEqual(pacing.next_address_at("warp"), 0)

    def test_own_connections_and_the_daily_reset(self):
        self.worked(25, NOW - 30)
        self.assertEqual(pacing.next_address_at("custom"), 0)
        self.assertEqual(pacing.next_address_at("vpn"), 0)
        self.assertEqual(pacing.next_address_at("warp", NOW + 13 * 3600 + 3900), 0)   # after 01:05 UTC

    def test_repeats_and_forgotten_addresses_dont_count(self):
        self.worked(20, NOW - 30)
        pacing.note_working(NOW - 11)
        pacing.forget_working(NOW - 11)
        self.assertEqual(pacing.next_address_at("warp"), 0)

    def test_guard_holds_chats_and_logs_once(self):
        import zen_guard as guard

        self.worked(20, NOW - 30)
        state = {"pending": {"chat": NOW}}
        with (
            patch.object(guard, "_egress_mode", return_value="warp"),
            patch.object(guard, "_save_state"),
            patch.object(guard, "_maintenance_block", return_value=False),
            patch.object(guard, "append_log") as log,
            patch.object(guard, "_rotate_connection") as rotate,
            patch.object(guard.time, "time", return_value=NOW),
        ):
            guard._rotate(state, "mock-warp")
            guard._rotate(state, "mock-warp")
            rotate.assert_not_called()
            self.assertEqual(state["next_address_at"], NOW + 60)
            self.assertEqual(log.call_count, 1)
            later = NOW - 30 + 19 + 300
            self.clock.return_value = later
            with patch.object(guard.time, "time", return_value=later):
                guard._retry_waiting_address(state, "mock-warp", later)
            rotate.assert_called_once()
            self.assertNotIn("next_address_at", state)

    def test_guard_counts_working_addresses_on_shared_connections_only(self):
        import zen_guard as guard

        with patch.object(guard, "_egress_mode", return_value="custom"):
            guard._count_good_ip({"last_ok_hop": NOW - 5}, verified=True)
        with patch.object(guard, "_egress_mode", return_value="tor"):
            state = {"last_ok_hop": NOW - 4}
            guard._count_good_ip(state, verified=False)
            guard._count_good_ip(state, verified=False)
            guard._uncount_unverified_ip(state)
            guard._count_good_ip({"last_ok_hop": NOW - 3}, verified=True)
        with pacing._db() as db:
            self.assertEqual(db.execute("SELECT at FROM working").fetchall(), [(NOW - 3,)])


if __name__ == "__main__":
    unittest.main()
