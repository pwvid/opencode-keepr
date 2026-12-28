"""Night mode (src/night.py): when it ends, when it turns the PC off, and which chats count as working.
Run: python tools\\test_night.py   (temp folder; never touches the PC's sleep or power)"""
import json
import os
import sqlite3
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

TMP = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
os.environ["LOCALAPPDATA"] = TMP.name
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

import night  # noqa: E402


class Base(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(dir=TMP.name))
        self.said, self.awake, self.off = [], [], []
        self.now = time.time()


class Ends(Base):
    def make(self):
        return night.NightMode(lambda what, st: self.said.append(what), self.dir / "night.json")

    def tick(self, n, seconds, chats):
        self.now += seconds
        n.tick(self.now, lambda: chats, self.awake.append, lambda: self.off.append(1))

    def test_awake_only_while_it_lasts(self):
        n = self.make()
        self.tick(n, 0, 1)
        self.assertEqual(self.awake, [])
        n.set(True)
        self.tick(n, 10, 1)
        self.tick(n, 10, 0)
        self.tick(n, 200, 1)      # one step after another: not finished
        self.tick(n, 10, 0)
        self.tick(n, 290, 0)
        self.assertEqual((self.awake, self.said), ([True], []))
        self.tick(n, 20, 0)
        self.assertEqual((self.awake, self.said, self.off, n.on), ([True, False], ["done"], [], False))
        self.assertFalse((self.dir / "night.json").exists())

    def test_turns_the_pc_off_once_after_the_countdown(self):
        n = self.make()
        n.set(True, True)
        for s, chats in ((1, 1), (1, 0), (301, 0)):
            self.tick(n, s, chats)
        self.assertEqual((self.said, self.off), (["countdown"], []))
        self.tick(n, 30, 0)
        self.assertEqual(self.off, [])
        self.tick(n, 31, 0)
        self.tick(n, 31, 0)
        self.assertEqual((self.off, n.on, (self.dir / "night.json").exists()), ([1], False, False))

    def test_never_turned_off_when_cancelled_or_something_starts_or_nothing_worked(self):
        for case in ("cancel", "uncheck", "chat", "idle"):
            n = self.make()
            n.set(True, True)
            self.tick(n, 1, 0 if case == "idle" else 1)
            self.tick(n, 1, 0)
            self.tick(n, 301, 0)
            if case == "cancel":
                n.set(False)
            elif case == "uncheck":
                n.set(True, False)
            self.tick(n, 20, 1 if case == "chat" else 0)
            self.tick(n, 45, 0)
            self.assertEqual(self.off, [], case)
            n.set(False)

    def test_survives_a_restart_but_not_until_another_day(self):
        self.make().set(True, True)
        self.assertEqual((self.make().on, self.make().shutdown), (True, True))
        (self.dir / "night.json").write_text(json.dumps({"since": self.now - 86400, "shutdown": True}))
        self.assertFalse(self.make().on)


class Working(Base):
    def db(self, sessions, new=True):
        p = self.dir / "oc.db"
        c = sqlite3.connect(p)
        c.execute("CREATE TABLE session_v2 (id, parent_id" + (", time_busy, time_idle)" if new else ")"))
        c.execute("CREATE TABLE session_message (session_id, time_updated)")
        c.execute("CREATE TABLE session_part (session_id, time_updated)")
        for s in sessions:
            c.execute(f"INSERT INTO session_v2 VALUES ({','.join('?' * len(s))})", s)
        c.commit()
        return p, c

    def count(self, p, running=True):
        with patch.object(night, "_opencode_running", return_value=running):
            return night.working_chats(p, self.now)

    def test_new_opencode(self):
        ms = int(self.now * 1000)
        p, c = self.db([("a", None, ms - 5000, None), ("sub", "a", ms - 4000, ms - 9000), ("b", None, ms - 9000, ms - 1000),
                        ("left", None, ms - 9 * 3600_000, None), ("long", None, ms - 9 * 3600_000, None), ("c", None, None, None)])
        c.execute("INSERT INTO session_part VALUES ('long', ?)", (ms - 60_000,))
        c.commit()
        self.assertEqual(self.count(p), 2)            # a (with its subagent) and long
        self.assertEqual(self.count(p, running=False), 0)

    def test_older_opencode_and_chats_waiting_for_an_ip(self):
        ms = int(self.now * 1000)
        p, c = self.db([("a", None), ("b", None)], new=False)
        c.execute("INSERT INTO session_message VALUES ('a', ?), ('b', ?)", (ms - 60_000, ms - 3600_000))
        c.commit()
        self.assertEqual(self.count(p), 1)
        night.GUARD_STATE_FILE.parent.mkdir(parents=True, exist_ok=True)
        night.GUARD_STATE_FILE.write_text(json.dumps({"pending": {"b": 1}}))
        self.addCleanup(night.GUARD_STATE_FILE.unlink)
        self.assertEqual(self.count(p), 2)
        self.assertEqual(self.count(p, running=False), 1)


if __name__ == "__main__":
    unittest.main()
