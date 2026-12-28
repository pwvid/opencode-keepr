"""4.1.4: the app asks openhop.cfd much less often, above all while the site is failing (its free daily quota).

    python tools\\test_backoff.py

Covers Turbo (src/turbo.py), the ranking upload (src/rank.py) and the update check (src/updater.py). Nothing leaves
this PC: LOCALAPPDATA points at a temp folder and every request is replaced by a fake.
"""
from __future__ import annotations

import json
import os
import sys
import tempfile
import time
from pathlib import Path
from unittest.mock import patch

TMP = Path(tempfile.mkdtemp(prefix="openhop-backoff-test-"))
os.environ["LOCALAPPDATA"] = str(TMP)
os.environ["XDG_DATA_HOME"] = str(TMP)
os.environ.pop("OPENHOP_TURBO", None)
os.environ["OPENHOP_TURBO_ROUTE"] = "direct"   # a route always exists, so only the back-off can stop a request
sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "src"))

import turbo  # noqa: E402

assert str(turbo.TURBO_FILE).startswith(str(TMP)), "must never use the real openhop folder"

passed = failed = 0


def check(name: str, cond: bool, extra: str = "") -> None:
    global passed, failed
    if cond:
        passed += 1
        print(f"  ok   {name}")
    else:
        failed += 1
        print(f"  FAIL {name} {extra}")


M = 60
H = 3600

print("turbo: back-off after failures")
W = turbo.backoff_wait
check("5, 10, 20, 40, 80 min, then 2 h", [W(n, 0.5) / M for n in range(1, 8)] == [5, 10, 20, 40, 80, 120, 120])
check("no failure -> no wait", W(0) == 0)
rs = [W(3) for _ in range(300)]
check("+-20 % at random, so apps don't come back together",
      all(20 * M * 0.8 <= r <= 20 * M * 1.2 for r in rs) and len({round(r) for r in rs}) > 100)


class FakeSite:
    """Replaces turbo._request: answers with `status` and counts the requests."""
    def __init__(self) -> None:
        self.status = 503
        self.calls: list[tuple] = []

    def __call__(self, route, method, path, body=None, timeout=6.0):
        self.calls.append((method, path))
        if self.status == 200:
            if method == "POST":
                return 200, {"ok": True, "stored": True, "entries": [], "next": 5, "total": 0}
            return 200, {"ok": True, "entries": [], "next": 5, "total": 0}
        return self.status, {}


def fresh_state() -> None:
    turbo.TURBO_FILE.unlink(missing_ok=True)
    turbo.FEED_FILE.unlink(missing_ok=True)


site = FakeSite()
clock = [1_800_000_000.0]
with patch.object(turbo, "_request", site), patch.object(turbo.time, "time", lambda: clock[0]):
    fresh_state()
    # The site is out of its daily quota: every request fails.
    for status in (503, 429, 0, 522):
        fresh_state()
        site.calls.clear()
        site.status = status
        turbo.sync("warp")
        turbo.sync("warp")
        turbo.sync("warp", force=True)
        st = turbo._load()
        check(f"list {status or 'no answer'}: one request, then it waits", len(site.calls) == 1 and st.get("fails") == 1,
              str(site.calls))
    fresh_state()
    site.status = 503
    site.calls.clear()
    t0 = clock[0]
    # Simulate a whole afternoon with the site down: the guard calls sync() every minute (busy) or 10 minutes.
    while clock[0] < t0 + 10 * H:
        turbo.sync("warp")
        clock[0] += 60
    n = len(site.calls)
    check("site down for 10 h: at most ~10 list requests (was ~40)", 5 <= n <= 10, str(n))
    st = turbo._load()
    check("the wait grows to about 2 h", st["retry_at"] - st["last_try"] >= 2 * H * 0.8, str(st))
    # The report of a used-up exit doesn't hammer it either.
    before = len(site.calls)
    ok, why = turbo.report_hit("warp", "2001:db8::1")
    check("report while waiting: not sent, no delay", not ok and len(site.calls) == before, why)
    # The site comes back: after the wait, one request works and everything is normal again.
    site.status = 200
    clock[0] = st["retry_at"] + 1
    check("after the wait it asks again and recovers", turbo.sync("warp") and turbo._load().get("fails") == 0)
    check("recovered: no retry_at left", "retry_at" not in turbo._load())
    ok, why = turbo.report_hit("warp", "2001:db8::1")
    check("report_hit works again when the site is up", ok and why == "listed", why)
    check("a report counts in status", turbo.status()["reported_today"] == 1)

    print("turbo: calm normal cadence")
    fresh_state()
    site.calls.clear()
    site.status = 200
    t0 = clock[0]
    while clock[0] < t0 + 24 * H:   # window closed: no notices feed, the guard asks itself
        turbo.sync("warp")
        clock[0] += 10 * M
    n = len(site.calls)
    check("no feed: about one list request every 90 min (16/day, was 48)", 15 <= n <= 17, str(n))
    fresh_state()
    site.calls.clear()
    t0 = clock[0]
    while clock[0] < t0 + 24 * H:   # window open: the notices request brings the list every 30-60 min
        if int(clock[0] - t0) % (40 * M) == 0:
            turbo.save_feed({"ok": True, "full": False, "next": 9, "total": 0, "entries": []})
        turbo.sync("warp")
        clock[0] += 10 * M
    check("with the notices feed: the guard never asks itself", site.calls == [], str(site.calls))

    print("turbo: forced syncs keep a minimum gap")
    fresh_state()
    site.calls.clear()
    for _ in range(5):
        turbo.sync("tor", force=True)
        clock[0] += 60
    check("5 forced syncs in 5 min -> 1 request", len(site.calls) == 1, str(site.calls))
    clock[0] += turbo.MIN_ASK_GAP
    turbo.sync("tor", force=True)
    check("after MIN_ASK_GAP a forced sync asks again", len(site.calls) == 2, str(site.calls))
    # A report is never held back by the gap (it's the one request that matters when the limit is hit).
    ok, why = turbo.report_hit("tor", "185.220.101.4")
    check("report right after a list request is still sent", ok and site.calls[-1][0] == "POST", why)

    print("turbo: a turbo.json from before 4.1.4")
    fresh_state()
    st = turbo._state()
    st.update(fails=3, last_try=clock[0] - 5 * M, last_error="list 503")   # no retry_at
    turbo._save(st)
    site.calls.clear()
    turbo.sync("warp", force=True)
    check("old state: still waits (20 min after 3 failures)", site.calls == [])
    clock[0] += 16 * M
    turbo.sync("warp", force=True)
    check("old state: asks once the wait is over", len(site.calls) == 1)
    st = turbo._state()
    st.update(fails=6, last_try=clock[0], retry_at=clock[0] + 400 * 24 * H)   # a clock that went backwards
    turbo._save(st)
    clock[0] += 3 * H
    check("a wait can never be longer than ~2.4 h", not turbo._backing_off(turbo._load(), clock[0]))

print("rank: upload after failures")
import rank  # noqa: E402

R = rank.retry_wait
check("busy site: 15, 30, 60, 120 min, then 4 h",
      [R("http_503", n, 0.5) / M for n in range(1, 7)] == [15, 30, 60, 120, 240, 240])
check("429 and offline count as busy", R("http_429", 1, 0.5) == 15 * M and R("offline", 1, 0.5) == 15 * M)
check("other errors start at 1 h", R("bad_answer", 1, 0.5) == H and R("http_400", 2, 0.5) == 2 * H)
rank.RANK_DIR.mkdir(parents=True, exist_ok=True)
with patch.object(rank, "joined", return_value=True), patch.object(rank, "_messages_since", return_value=[]), \
        patch.object(rank, "_hops_total", return_value=0), \
        patch.object(rank, "_call", return_value={"ok": False, "code": "http_503"}) as call:
    rank._write_state({})
    t = time.time()
    rank.sync()
    st1 = rank._read_state()
    rank._write_state({**st1, "next_at": 0})
    rank.sync()
    st2 = rank._read_state()
    check("failures in a row are counted", st2.get("fails") == 2 and call.call_count == 2)
    check("second failure waits about 30 min", 24 * M <= st2["next_at"] - t <= 37 * M, str(st2["next_at"] - t))
    rank.sync()
    check("no upload while waiting", call.call_count == 2)
with patch.object(rank, "joined", return_value=True), patch.object(rank, "_messages_since", return_value=[]), \
        patch.object(rank, "_hops_total", return_value=0), \
        patch.object(rank, "_call", return_value={"ok": True, "mark": 0, "next_in": 60}):
    rank._write_state({**rank._read_state(), "next_at": 0})
    t = time.time()
    rank.sync()
    st = rank._read_state()
    check("success clears the failures", "fails" not in st)
    check("the server can't make it upload more than every 30 min", st["next_at"] - t >= 30 * M - 5)

print("updater: opening the window doesn't re-check every time")
import updater  # noqa: E402

with patch.object(updater, "check", return_value={"checked": 1}) as chk:
    updater._state["checked"] = time.time() - 10 * M
    updater.check_if_stale()
    check("checked 10 min ago -> no request", chk.call_count == 0)
    updater._state["checked"] = time.time() - 2 * H
    updater.check_if_stale()
    check("checked 2 h ago -> asks", chk.call_count == 1)
    updater._state["checked"] = 0
    updater.check_if_stale()
    check("never checked -> asks", chk.call_count == 2)

print(f"\n{passed} passed, {failed} failed  (temp folder {TMP})")
sys.exit(1 if failed else 0)
