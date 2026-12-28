"""Offline: chat_handoff reads answers the way OpenCode 2.6 stores them (text and tool calls in session_part).

Run from openhop/: python tools\\test_chat_parts.py
"""
import json
import os
import sqlite3
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

TMP = Path(tempfile.mkdtemp(prefix="openhop-chat-parts-"))
os.environ["LOCALAPPDATA"] = str(TMP / "localappdata")
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
import chat_handoff  # noqa: E402

A = "ses_aaaaaaaaaaaaaaaa"


class Base(unittest.TestCase):
    NEW = True   # OpenCode 2.6: message ids and a session_part table

    def setUp(self):
        self.db = TMP / f"oc-{time.time_ns()}.db"
        con = sqlite3.connect(self.db)
        if self.NEW:
            con.execute("CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, seq INTEGER, data TEXT)")
            con.execute("CREATE TABLE session_part (message_id TEXT, session_id TEXT, ordinal INTEGER, type TEXT, "
                        "data TEXT)")
        else:
            con.execute("CREATE TABLE session_message (session_id TEXT, type TEXT, seq INTEGER, data TEXT)")
        con.execute("CREATE TABLE session_v2 (id TEXT, parent_id TEXT, title TEXT, directory TEXT, agent TEXT, "
                    "model TEXT, time_archived INTEGER)")
        con.execute("INSERT INTO session_v2 VALUES (?,NULL,'Work',?,'build',?,NULL)",
                    (A, str(TMP), '{"id":"m-free","providerID":"opencode","variant":"max"}'))
        con.commit(), con.close()
        p = patch.object(chat_handoff, "opencode_db_path", lambda: self.db)
        p.start(), self.addCleanup(p.stop)
        self.seq = 0

    def message(self, kind, data, parts=()):
        self.seq += 1
        mid = f"msg_{self.seq:04d}"
        con = sqlite3.connect(self.db)
        if self.NEW:
            con.execute("INSERT INTO session_message VALUES (?,?,?,?,?)", (mid, A, kind, self.seq, json.dumps(data)))
            con.executemany("INSERT INTO session_part VALUES (?,?,?,?,?)",
                            [(mid, A, i, p["type"], json.dumps(p)) for i, p in enumerate(parts)])
        else:
            con.execute("INSERT INTO session_message VALUES (?,?,?,?)", (A, kind, self.seq, json.dumps(data)))
        con.commit(), con.close()


class OpenCode26(Base):
    def test_answers_count_output_tokens(self):
        self.message("user", {"text": "Build the shop"})
        self.message("assistant", {"content": [], "tokens": {"output": 40}},
                     [{"type": "text", "text": "Done with step one"}])
        self.message("assistant", {"content": [], "tokens": {"output": 0}, "error": {"type": "provider.free-limit"}})
        self.message("assistant", {"content": [], "tokens": {"output": 12}},
                     [{"type": "tool", "name": "shell", "state": {"input": {"command": "npm test"}}}])
        self.assertEqual(chat_handoff.answers(A), 2)

    def test_a_chat_with_no_answer_yet(self):
        self.message("user", {"text": "Hi"})
        self.message("assistant", {"content": [], "tokens": {"output": 0}, "error": {"type": "provider.free-limit"}})
        self.assertEqual(chat_handoff.answers(A), 0)

    def test_the_new_chat_gets_the_latest_texts_and_tools(self):
        self.message("user", {"text": "Build the shop"})
        self.message("assistant", {"content": [], "tokens": {"output": 40}}, [
            {"type": "reasoning", "text": "Next the cart"},
            {"type": "text", "text": "The product page is finished"},
            {"type": "tool", "name": "shell", "state": {"input": {"command": "npm test"}}}])
        md = chat_handoff.build_handoff(A)
        self.assertIn("Build the shop", md)
        self.assertIn("The product page is finished", md)
        self.assertIn("shell: npm test", md)
        self.assertIn("Next the cart", md)


class OlderDatabase(Base):
    NEW = False   # no message ids, everything inside the message

    def test_still_read_from_the_message(self):
        self.message("user", {"text": "Build the shop"})
        self.message("assistant", {"content": [{"type": "text", "text": "The product page is finished"}]})
        self.assertEqual(chat_handoff.answers(A), 1)
        self.assertIn("The product page is finished", chat_handoff.build_handoff(A))


if __name__ == "__main__":
    unittest.main()
