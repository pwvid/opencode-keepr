"""openhop and its plugin inside OpenCode 2.6+: chats on hold at the limit, and the plugin's files. All fake: temp
folders, no network, no OpenCode.

    python tools\\test_oc_bridge.py
"""
from __future__ import annotations

import json
import os
import sqlite3
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

TMP = Path(tempfile.mkdtemp(prefix="openhop-bridge-"))
for key in ("LOCALAPPDATA", "USERPROFILE", "XDG_DATA_HOME", "XDG_CONFIG_HOME"):
    os.environ[key] = str(TMP)
sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "src"))

import auto_resume  # noqa: E402
import chat_handoff  # noqa: E402
import ip_probe  # noqa: E402
import oc_bridge as b  # noqa: E402
import oc_plugin  # noqa: E402
import zen_guard as g  # noqa: E402

assert str(b.GUARD_DIR).startswith(str(TMP)), "must never use the real openhop folder"
A, B = "ses_aaaaaaaa1", "ses_bbbbbbbb2"


class Base(unittest.TestCase):
    def setUp(self):
        for f in b.GUARD_DIR.glob("*") if b.GUARD_DIR.is_dir() else []:
            if f.is_file():
                f.unlink()
        b._holds.clear(), b._ended.clear(), b._reported.clear()
        g._wall["at"] = 0.0


class Hold(Base):
    def test_waits_until_let_go_and_writes_nothing(self):
        self.assertEqual(b.poll(A, 2), "wait")
        self.assertEqual(b.poll(A, 2), "wait")
        with patch.object(auto_resume, "resume_sessions") as send, patch.object(auto_resume, "clear_opencode_free_limit", return_value=0):
            self.assertTrue(auto_resume.resume_active_session([A])[0])
        send.assert_not_called()
        self.assertEqual(b.poll(A, 2), "go")

    def test_only_the_chats_not_on_hold_get_a_message(self):
        b.poll(A, 2)
        with patch.object(auto_resume, "resume_sessions", return_value=(1, [])) as send, \
                patch.object(auto_resume, "clear_opencode_free_limit", return_value=0):
            auto_resume.resume_active_session([A, B])
        send.assert_called_once_with([B])

    def test_an_old_go_does_not_count_for_the_next_limit(self):
        b.poll(A, 2)
        b.let_go([A])
        self.assertEqual(b.poll(A, 2), "go")
        time.sleep(0.02)
        self.assertEqual(b.poll(A, 3), "wait")
        self.assertEqual(b.poll(A, 3), "wait")
        self.assertEqual(b.waiting().keys(), {A})

    def test_gives_up_after_the_longest_wait_even_across_addresses(self):
        t = time.time()
        b.poll(A, 2, now=t)
        for i in range(1, 4 * 3600 // 10):
            answer = b.poll(A, 2, now=t + i * 10)
            if answer != "wait":
                break
        self.assertEqual(answer, "stop")
        self.assertAlmostEqual(i * 10, b.HOLD_MAX, delta=20)

    def test_a_chat_that_stops_asking_is_not_waiting(self):
        b.poll(A, 2)
        self.assertEqual(b.waiting(now=time.time() + 60), {})

    def test_does_not_hold_when_openhop_cannot_help(self):
        with patch.object(b, "is_openhop_off", return_value=True):
            self.assertEqual(b.poll(A, 2), "stop")
        with patch.object(auto_resume, "is_auto_resume_enabled", return_value=False):
            self.assertEqual(b.poll(A, 2), "stop")

    def test_refuses_odd_ids(self):
        for sid in ("", "../x", "ses_", "ses_a b"):
            self.assertEqual(b.poll(sid, 2), "stop")

    def test_the_address_test_chat_is_never_on_hold(self):
        self.assertEqual(b.poll(A, 2), "wait", "a new test chat isn't known as such yet")
        b._write(ip_probe.STATE_FILE, {"sid": A, "recent": [A]})
        self.assertEqual(b.waiting(), {}, "the guard doesn't take it for one of the user's")
        self.assertEqual(b.poll(A, 2), "stop")
        self.assertEqual(b._read(b.HOLDS_FILE), {})
        self.assertEqual(b.poll(A, 3), "stop")
        self.assertEqual(b.poll(B, 2), "wait")

    def test_a_chat_opencode_refuses_ends(self):
        b.poll(A, 2)
        b._write(b.GUARD_STATE_FILE, {"refused": {A: {"at": time.time() + 1, "held": True}}})
        self.assertEqual(b.poll(A, 2), "stop")


class Stopped(Base):
    def test_stopped_chat_is_never_carried_on(self):
        for ended in (False, True):
            self.setUp()
            b.poll(A, 2)
            state = {"pending": {A: time.time(), B: time.time()}}
            b.stop(A, ended=ended)
            wall, sessions = g._add_plugin_walls(state, int(time.time()), True, [A])
            self.assertEqual((wall, sessions), (False, []))
            self.assertEqual(list(state["pending"]), [B])
            self.assertNotEqual(b.poll(B, 2), "stop")

    def test_using_it_again_counts_as_new(self):
        b.poll(A, 2)
        b.stop(A, ended=True)
        self.assertEqual(b.stopped(), {A})
        b.poll(A, 2)
        self.assertEqual(b.stopped(), set())


class Guard(Base):
    def test_a_chat_on_hold_is_a_limit_once(self):
        b.poll(A, 2)
        state: dict = {}
        self.assertEqual(g._add_plugin_walls(state, 100, False, []), (True, [A]))
        self.assertEqual(state["pending"], {A: 100})
        self.assertEqual(g._add_plugin_walls(state, 110, False, []), (False, []))
        self.assertEqual(state["pending"], {A: 110}, "stays on the waiting list while it waits")

    def test_other_limits_are_kept(self):
        self.assertEqual(g._add_plugin_walls({}, 100, True, [B]), (True, [B]))
        self.assertEqual(g._add_plugin_walls({}, 100, True, []), (True, []))


class Message(Base):
    def test_says_who_writes_it(self):
        self.assertTrue(auto_resume.resume_message().startswith("[openhop] "))


class Bar(Base):
    def test_phases(self):
        now = time.time()
        b._write(b.GUARD_STATE_FILE, {"last_ok_hop": now - 60, "failed_hops": 2, "hops_max": 6})
        self.assertEqual(b.bar()["phase"], "ok")
        b.poll(A, 2)
        self.assertEqual([b.bar()[k] for k in ("phase", "n", "max", "held")], ["search", 3, 6, [A]])
        b._write(b.GUARD_STATE_FILE, {"backoff_until": now + 100, "failed_hops": 6, "hops_max": 6})
        self.assertRegex(b.bar()["back"], r"^\d\d:\d\d$")


class Closed(Base):
    """A chat OpenCode refuses on addresses that work: the bar offers to carry on in a new one."""

    def setUp(self):
        super().setUp()
        b._closed_cache["at"] = 0.0
        self.db = TMP / f"closed-{time.time_ns()}.db"
        con = sqlite3.connect(self.db)
        con.execute("CREATE TABLE session_message (session_id TEXT, type TEXT, seq INTEGER, data TEXT)")
        con.execute("CREATE TABLE session_v2 (id TEXT, parent_id TEXT, title TEXT, directory TEXT, agent TEXT, model TEXT, "
                    "time_archived INTEGER)")
        con.executemany("INSERT INTO session_v2 VALUES (?,?,?,?,?,?,NULL)", [
            (A, None, "Work", str(TMP), "build", '{"id":"m-free","providerID":"opencode","variant":"max"}'),
            (B, A, "Sub-agent", str(TMP), "build", None)])
        con.commit(), con.close()
        for m in (b, chat_handoff):
            p = patch.object(m, "opencode_db_path", lambda: self.db)
            p.start(), self.addCleanup(p.stop)
        chat_handoff.MAP_FILE.unlink(missing_ok=True)

    def row(self, sid, kind, data):
        con = sqlite3.connect(self.db)
        con.execute("INSERT INTO session_message VALUES (?,?,(SELECT COUNT(*) FROM session_message),?)",
                    (sid, kind, json.dumps(data)))
        con.commit(), con.close()

    def refuse(self, sid):
        b.GUARD_STATE_FILE.parent.mkdir(parents=True, exist_ok=True)
        b.GUARD_STATE_FILE.write_text(json.dumps({"refused": {sid: {"at": time.time(), "tries": 3, "held": True}}}), encoding="utf-8")

    def test_shown_until_the_chat_answers_again(self):
        for error in ({"type": "provider.free-limit"}, {"type": "provider.quota", "message": "Free limit reached on this address (openhop)."}):
            self.row(A, "assistant", {"error": error})
            self.refuse(A)
            b._closed_cache["at"] = 0.0
            self.assertEqual(b.closed_chats(), {A: ""})
            self.row(A, "assistant", {"content": [{"type": "text", "text": "hi"}]})
            b._closed_cache["at"] = 0.0
            self.assertEqual(b.closed_chats(), {})

    def test_a_real_quota_error_is_not_ours(self):
        self.row(A, "assistant", {"error": {"type": "provider.quota", "message": "Your key has no balance"}})
        self.refuse(A)
        self.assertEqual(b.closed_chats(), {})

    def test_a_sub_agent_points_to_the_chat_on_screen(self):
        self.row(B, "assistant", {"error": {"type": "provider.free-limit"}})
        self.refuse(B)
        self.assertEqual(b.closed_chats(), {A: ""})

    def test_moves_once_with_the_same_model(self):
        self.row(A, "user", {"text": "Build the shop"})
        self.row(A, "assistant", {"error": {"type": "provider.free-limit"}})
        self.refuse(A)
        calls = []

        def api(_cli, op, *args):
            calls.append((op, json.loads(args[-1])))
            return '{"data":{"id":"ses_new1"}}'

        with patch.object(auto_resume, "_resume_cli", return_value=("cli", "")), patch("opencode_extras.service_api", api):
            self.assertEqual(b.move(A), {"ok": True, "session": "ses_new1"})
            self.assertEqual(b.move(A), {"ok": True, "session": "ses_new1"})
        self.assertEqual([c[0] for c in calls], ["session.create", "session.prompt"])
        self.assertEqual(calls[0][1]["model"], {"providerID": "opencode", "id": "m-free", "variant": "max"})
        self.assertEqual(calls[0][1]["location"], {"directory": str(TMP)})
        self.assertIn("Build the shop", (chat_handoff.HANDOFF_DIR / f"{A}.md").read_text(encoding="utf-8"))

    def test_only_a_closed_chat_can_be_moved(self):
        self.row(A, "assistant", {"error": {"type": "provider.free-limit"}})
        self.assertEqual(b.move(A), {"ok": False})


class Files(Base):
    def test_install_and_remove(self):
        d = TMP / "plug" / "openhop"
        self.assertTrue(oc_plugin.install(d) and oc_plugin.installed(d))
        before = {p: p.stat().st_mtime_ns for p in d.rglob("*") if p.is_file()}
        (d / "index.js").write_text("old", encoding="utf-8")
        self.assertFalse(oc_plugin.installed(d))
        oc_plugin.install(d)
        changed = [p.name for p, t in before.items() if p.stat().st_mtime_ns != t]
        self.assertEqual(changed, ["index.js"], "the window part isn't rewritten: OpenCode would ask again")
        self.assertTrue(oc_plugin.remove(d) and not d.exists())

    def test_never_touches_someone_elses_folder(self):
        d = TMP / "other" / "openhop"
        d.mkdir(parents=True)
        (d / "package.json").write_text('{"name": "mine"}', encoding="utf-8")
        self.assertFalse(oc_plugin.install(d) or oc_plugin.remove(d))
        self.assertEqual([p.name for p in d.iterdir()], ["package.json"])

    def test_same_texts_in_every_language(self):
        import json
        keys = [sorted(json.loads(t)) for t in oc_plugin.LOCALES.values()]
        self.assertEqual(keys[0], keys[1])


class EditProject(Base):
    PROJECTS = [{"id": "p1", "canonical": "C:\\work\\one"},
                {"id": "p2", "canonical": "C:\\work\\two", "sandboxes": ["C:\\tree\\two"], "name": "Shop",
                 "icon": {"color": "blue", "override": "data:x"}, "commands": {"start": "npm i"}}]

    def run_with(self, fn, *args):
        import opencode_extras as e
        calls = []

        def api(_cli, op, *rest):
            calls.append((op, *rest))
            return json.dumps(self.PROJECTS)

        with patch.object(auto_resume, "_resume_cli", return_value=("oc", "")), patch.object(e, "service_api", api):
            return getattr(e, fn)(*args), calls

    def test_reads_it_by_id_or_by_folder(self):
        want = {"ok": True, "id": "p2", "name": "Shop", "folder": "two", "color": "blue", "start": "npm i"}
        self.assertEqual(self.run_with("get_project", "p2", "C:\\work\\one")[0], want)
        self.assertEqual(self.run_with("get_project", "", "C:\\tree\\two")[0], want)
        self.assertEqual(self.run_with("get_project", "", "C:\\elsewhere")[0]["error"], "no_project")

    def test_saves_only_what_the_dialog_edits(self):
        done, calls = self.run_with("set_project", "p2", "Tienda", "red", "")
        self.assertTrue(done["ok"])
        self.assertEqual(calls[0][:3], ("project.update", "--param", "projectID=p2"))
        self.assertEqual(json.loads(calls[0][-1]), {"name": "Tienda", "commands": {"start": ""}, "icon": {"color": "red"}})
        self.assertNotIn("icon", json.loads(self.run_with("set_project", "p2", "Tienda", "", "")[1][0][-1]))

    def test_nothing_else_gets_through(self):
        for args in (("../p2", "a", "red", ""), ("p2", "a", "url(x)", ""), ("p2", "a" * 201, "", ""), ("p2", "a", "", "x" * 9000)):
            self.assertEqual(self.run_with("set_project", *args), ({"ok": False, "error": "bad_request"}, []))


class Goals(Base):
    """OpenCode's /goal: the limit can also catch its reviewer, which the plugin can't keep waiting."""
    def setUp(self):
        super().setUp()
        self.db = TMP / "goal.db"
        self.db.unlink(missing_ok=True)
        con = sqlite3.connect(self.db)
        con.execute("CREATE TABLE kv (key TEXT, value TEXT)")
        con.execute("CREATE TABLE session_v2 (id TEXT, directory TEXT)")
        con.execute("CREATE TABLE session_message (session_id TEXT, type TEXT, time_created INTEGER, data TEXT)")
        con.executemany("INSERT INTO session_v2 VALUES (?, '')", [(A,), (B,)])
        con.commit(), con.close()
        p = patch.object(auto_resume, "opencode_db_path", return_value=self.db)
        p.start(), self.addCleanup(p.stop)

    def goal(self, sid, status, reason):
        con = sqlite3.connect(self.db)
        con.execute("INSERT INTO kv VALUES (?, ?)", (
            "plugin:006f00700065006e0063006f00640065002e0067006f0061006c:session:" + sid,
            json.dumps({"status": status, "reason": reason})))
        con.commit(), con.close()

    def sent(self, sid):
        with patch.object(auto_resume, "_resume_cli", return_value=("oc.exe", "")), \
                patch.object(auto_resume, "_stop_stale_continue"), patch.object(auto_resume, "_verify"), \
                patch.object(auto_resume.subprocess, "Popen") as run:
            auto_resume.resume_sessions([sid])
        return run.call_args[0][0][1:]

    def test_a_goal_stopped_by_the_limit_is_resumed(self):
        self.goal(A, "paused", "The goal stopped after an error")
        self.goal(B, "paused", "The session failed: Free usage limit reached.")
        for sid in (A, B):
            self.assertEqual(self.sent(sid), ["api", "session.command", "--param", f"sessionID={sid}",
                                              "-d", '{"name": "goal", "text": "resume"}'])

    def test_a_goal_the_user_paused_or_that_ended_is_left_alone(self):
        self.goal(A, "paused", "Paused by the user")
        self.goal(B, "complete", "done")
        self.assertEqual([self.sent(A)[0], self.sent(B)[0]], ["run", "run"])

    def test_the_goals_own_turn_counts_as_arrived(self):
        con = sqlite3.connect(self.db)
        con.execute("INSERT INTO session_message VALUES (?, 'synthetic', 5000, ?)", (A, '{"metadata": {"source": "goal"}}'))
        con.execute("INSERT INTO session_message VALUES (?, 'synthetic', 5000, ?)", (B, '{"metadata": {"source": "other"}}'))
        con.commit(), con.close()
        self.assertIs(auto_resume.continue_arrived(A, 4000), True)
        self.assertIs(auto_resume.continue_arrived(B, 4000), False)


class Switches(Base):
    def test_the_window_part_follows_the_settings(self):
        f = b.DEST_DIR / "app_settings.json"
        f.parent.mkdir(parents=True, exist_ok=True)
        self.addCleanup(f.unlink, missing_ok=True)
        f.write_text('{"desktop_brand": false}', encoding="utf-8")
        self.assertEqual(b.bar()["brand"], False)

    def test_a_part_turned_off_stays_off_at_sign_in(self):
        import warp_keeper as k
        for mod, name in ((g, "guard"), (k, "keeper")):
            flag = b.DEST_DIR / f"{name}.disabled"
            flag.parent.mkdir(parents=True, exist_ok=True)
            flag.write_text("1", encoding="utf-8")
            self.addCleanup(flag.unlink, missing_ok=True)
            with patch.object(mod, "acquire_mutex", side_effect=AssertionError("it started")):
                self.assertEqual(mod.main(), 0)


if __name__ == "__main__":
    unittest.main()
