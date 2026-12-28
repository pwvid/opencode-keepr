"""Night mode: the PC doesn't go to sleep while a chat of OpenCode is working and, if asked, turns off at the end.

It runs in openhop's window/tray process. `NightMode.tick()` is called every few seconds: it looks at which chats are
working, keeps Windows awake meanwhile and, once nothing has worked for QUIET seconds, ends by itself.
"""

from __future__ import annotations

import json
import sqlite3
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Callable

from ouc_common import DEST_DIR, GUARD_STATE_FILE, NO_WINDOW_FLAGS, opencode_db_path

NIGHT_FILE = DEST_DIR / "night.json"
QUIET = 5 * 60            # nothing working for this long = finished (a chat can take a moment between two steps)
COUNTDOWN = 60            # before the PC turns off, with a notice to cancel it
STUCK_AFTER = 4 * 3600    # a chat marked as working that wrote nothing for this long was left behind
FORGET = 20 * 3600        # night mode left on from another day (the PC was turned off meanwhile)
EVERY = 10.0

_ES_CONTINUOUS, _ES_SYSTEM_REQUIRED = 0x80000000, 0x00000001


def _opencode_running() -> bool:
    import psutil
    for p in psutil.process_iter(["name"]):
        if (p.info.get("name") or "").lower().startswith("opencode"):
            return True
    return False


def working_chats(db: Path | None = None, now: float | None = None) -> int:
    """How many chats are working right now, the ones that wait for a new IP included. Subagents count as part of the
    chat that started them."""
    now = time.time() if now is None else now
    busy: set[str] = set()
    db = opencode_db_path() if db is None else db
    if db.is_file() and _opencode_running():
        try:
            con = sqlite3.connect(f"file:{db.as_posix()}?mode=ro", uri=True, timeout=3.0)
            try:
                have = {r[1] for r in con.execute("PRAGMA table_info(session_v2)")}
                if {"time_busy", "time_idle"} <= have:
                    rows = con.execute(
                        "SELECT id, parent_id FROM session_v2 s WHERE time_busy > COALESCE(time_idle, 0) AND MAX(time_busy, "
                        "COALESCE((SELECT MAX(time_updated) FROM session_message m WHERE m.session_id = s.id), 0), "
                        "COALESCE((SELECT MAX(time_updated) FROM session_part p WHERE p.session_id = s.id), 0)) > ?",
                        (int((now - STUCK_AFTER) * 1000),)).fetchall()
                else:   # older OpenCode: it doesn't say, so go by what was written in the last minutes
                    rows = con.execute(
                        "SELECT s.id, s.parent_id FROM session_v2 s WHERE EXISTS (SELECT 1 FROM session_message m "
                        "WHERE m.session_id = s.id AND m.time_updated > ?)", (int((now - QUIET) * 1000),)).fetchall()
            finally:
                con.close()
            busy = {str(parent or sid) for sid, parent in rows}
        except sqlite3.Error:
            pass
    try:   # stopped at the limit: Zen Guard carries them on once there's an address
        pending = json.loads(GUARD_STATE_FILE.read_text(encoding="utf-8")).get("pending")
        busy |= {str(s) for s in pending} if isinstance(pending, dict) else set()
    except (OSError, ValueError, AttributeError):
        pass
    return len(busy)


def _keep_awake(on: bool) -> None:
    """Windows ties this to the thread that asks, so it's always called from the same one. The screen may turn off."""
    if sys.platform == "win32":
        import ctypes
        ctypes.windll.kernel32.SetThreadExecutionState(_ES_CONTINUOUS | (_ES_SYSTEM_REQUIRED if on else 0))


def _turn_off_pc() -> None:
    # No waiting time here: with one, Windows would also force programs with unsaved work to close.
    subprocess.Popen(["shutdown", "/s", "/t", "0"], creationflags=NO_WINDOW_FLAGS)


class NightMode:
    def __init__(self, tell: Callable[[str, dict], None], file: Path = NIGHT_FILE):
        self._tell = tell           # tell("countdown" | "done", state)
        self._file = file
        self._lock = threading.Lock()
        self._awake = False
        self.on = self.shutdown = self.worked = False
        self.since = self.quiet_since = self.off_at = 0.0
        self.chats = 0
        try:
            d = json.loads(file.read_text(encoding="utf-8"))
            if time.time() - float(d["since"]) < FORGET:
                self.on, self.shutdown, self.since = True, d.get("shutdown") is True, float(d["since"])
        except (OSError, ValueError, KeyError, TypeError):
            pass

    def _save(self) -> None:
        if self.on:
            self._file.parent.mkdir(parents=True, exist_ok=True)
            self._file.write_text(json.dumps({"since": self.since, "shutdown": self.shutdown}), encoding="utf-8")
        else:
            self._file.unlink(missing_ok=True)

    def set(self, on: bool, shutdown: bool | None = None) -> None:
        with self._lock:
            if shutdown is not None:
                self.shutdown = shutdown
            if on != self.on:
                self.on, self.worked, self.quiet_since = on, False, 0.0
                self.since = time.time() if on else 0.0
            if not self.on or not self.shutdown:
                self.off_at = 0.0
            self._save()

    def state(self) -> dict:
        return {"on": self.on, "shutdown": self.shutdown, "chats": self.chats, "off_at": self.off_at,
                "ends_at": self.quiet_since + QUIET if self.on and self.quiet_since else 0,
                "available": sys.platform == "win32"}

    def tick(self, now: float | None = None, count: Callable[[], int] = working_chats,
             awake: Callable[[bool], None] = _keep_awake, turn_off: Callable[[], None] = _turn_off_pc) -> None:
        now = time.time() if now is None else now
        chats = count() if self.on else 0
        said = ""
        with self._lock:
            self.chats = chats
            if self.on:
                if chats:
                    self.worked, self.quiet_since, self.off_at = True, 0.0, 0.0
                elif not self.quiet_since:
                    self.quiet_since = now
                elif self.off_at and now >= self.off_at:
                    self.on, self.off_at = False, 0.0
                    self._save()        # first, so the PC doesn't come back with night mode on
                    said = "off"
                elif not self.off_at and now - self.quiet_since >= QUIET:
                    if self.shutdown and self.worked:
                        self.off_at = now + COUNTDOWN
                        said = "countdown"
                    else:
                        self.on = False
                        self._save()
                        said = "done" if self.worked else ""
            want = self.on
        if want != self._awake:
            awake(want)
            self._awake = want
        if said == "off":
            turn_off()
        elif said:
            self._tell(said, self.state())

    def run(self) -> None:
        while True:
            try:
                self.tick()
            except Exception:
                pass
            time.sleep(EVERY if not self.off_at else 1.0)
