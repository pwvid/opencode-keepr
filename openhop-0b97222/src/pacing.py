"""Pacing for new addresses taken from shared connections (WARP's shared addresses, Tor's exits).

Those addresses are one pool for every openhop user, and a used-up address only comes back at OpenCode's daily
reset. A PC that already had many working addresses today waits a little between new ones, so the heaviest
use is spread over the day and addresses stay free for everyone else.
"""

from __future__ import annotations

import sqlite3
import time
from contextlib import contextmanager
from dataclasses import dataclass

from ouc_common import DEST_DIR, L, append_log

PACING_FILE = DEST_DIR / "pacing.db"
SHARED_MODES = frozenset({"warp", "clean", "tor"})
RESET_OFFSET = 3900  # OpenCode's daily reset: a bit after 01:00 UTC (see ouc_common.next_free_reset)
KEEP_SECONDS = 3 * 86400


@dataclass(frozen=True)
class Pace:
    """Each step: (working addresses since the daily reset, seconds to leave after the last one)."""
    steps: tuple[tuple[int, int], ...]


# Usage figures, Nov 2026: 9 in 10 PCs get fewer than 20 working addresses a day, so they never wait.
PACE = Pace(steps=((20, 5 * 60), (30, 15 * 60), (50, 40 * 60)))


@contextmanager
def _db():
    PACING_FILE.parent.mkdir(parents=True, exist_ok=True)
    db = sqlite3.connect(PACING_FILE, timeout=3)
    try:
        with db:
            db.execute("CREATE TABLE IF NOT EXISTS working (at INTEGER PRIMARY KEY)")
            yield db
    finally:
        db.close()


def _log_error(exc: Exception) -> None:
    try:
        append_log(DEST_DIR / "logs" / "pacing.log", f"could not read or update the address pacing: {exc}")
    except OSError:
        pass


def _last_reset(now: int) -> int:
    reset = now // 86400 * 86400 + RESET_OFFSET
    return reset if now >= reset else reset - 86400


def next_address_at(mode: str, now: int | None = None) -> int:
    """0 when a new address can be taken now, else when (Unix time). Own connections are never paced."""
    if mode not in SHARED_MODES:
        return 0
    now = int(time.time()) if now is None else int(now)
    try:
        with _db() as db:
            count, last = db.execute("SELECT COUNT(*), MAX(at) FROM working WHERE at >= ?",
                                     (_last_reset(now),)).fetchone()
    except (OSError, sqlite3.Error) as exc:
        _log_error(exc)
        return 0
    gap = max((seconds for after, seconds in PACE.steps if count >= after), default=0)
    return int(last) + gap if gap and last and now < int(last) + gap else 0


def note_working(at: float) -> None:
    """A new shared address really worked (the guard checked it)."""
    try:
        with _db() as db:
            db.execute("INSERT OR IGNORE INTO working VALUES (?)", (int(at),))
            db.execute("DELETE FROM working WHERE at < ?", (int(at) - KEEP_SECONDS,))
    except (OSError, sqlite3.Error) as exc:
        _log_error(exc)


def forget_working(at: float) -> None:
    """The address counted by note_working() hit the limit right away after all."""
    try:
        with _db() as db:
            db.execute("DELETE FROM working WHERE at=?", (int(at),))
    except (OSError, sqlite3.Error) as exc:
        _log_error(exc)


def busy_message() -> str:
    return L("The shared addresses are very busy right now. Try again in a few minutes; "
             "openhop continues your waiting chats by itself.",
             "Las direcciones compartidas están muy solicitadas ahora mismo. Vuelve a probar en unos "
             "minutos; openhop continúa solo los chats que esperan.")
