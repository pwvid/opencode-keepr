"""openhop usage summary: how many IPs people really use per day, so the shared addresses can be shared out from data.

The guard counts what happens on this PC (new addresses, which of them were already used up, limits, 'continue'),
per UTC hour, in guard\\usage_days.json. Once a day finished, a short anonymous summary of it goes to openhop.cfd.

What one summary holds: the UTC day, the openhop version, a random id made on this PC (the site keeps only a
week-salted hash of it, so weeks can't be linked), and counts per UTC hour. Never an address, a chat, a message,
a file name or anything typed. The messages part is only a count of OpenCode Zen (free) answers per hour, how many
chats they were in and their token total. Since 4.0.0 also the ids of the ads the window showed that day (at most 40) and the app's language,
so advertisers get "approximate views". The switch is "share_usage" in app_settings.json (on unless turned off).
"""
from __future__ import annotations

import json
import os
import random
import secrets
import sqlite3
import threading
import time
import urllib.error
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

from ouc_common import DEST_DIR, GUARD_DIR, VERSION, append_log, opencode_db_path

USAGE_URL = "https://openhop.cfd/api/usage/day"
USAGE_FILE = GUARD_DIR / "usage_days.json"
SETTINGS_FILE = DEST_DIR / "app_settings.json"
LOG_FILE = DEST_DIR / "logs" / "usage.log"

# What the guard counts, per UTC hour:
#   hop      a new address was set (any mode)
#   good     the IP test chat got an answer on it (it works)
#   spent    the IP test chat found it already used up by someone else
#   untested no IP test (the setting is off, or the test couldn't tell)
#   rewall   the limit came back within 3 min of a new address (used up, found the slow way)
#   limit    one of the user's chats hit the free limit
#   cont     'continue' sent to the user's chats (one per chat)
#   pause    rotation paused because many new addresses in a row were used up
EVENTS = ("hop", "good", "spent", "untested", "rewall", "limit", "cont", "pause")
MODES = ("warp", "tor", "vpn", "custom")
# "spent" addresses: how long until they get their free messages back (tells how recently someone used them up).
BACK_BUCKETS = ((5 * 60, "5m"), (30 * 60, "30m"), (2 * 3600, "2h"), (6 * 3600, "6h"), (12 * 3600, "12h"),
                (10 ** 9, "more"))
KEEP_DAYS = 10
SEND_DAYS = 7            # a PC that was off for a while sends at most the last week
SEND_EVERY = 3600        # look for finished days at most once an hour (a local check: no request if none is due)
# When the site can't take a summary (no answer, 404, 429, 5xx: often its daily quota running out), wait 1 h,
# doubled for each failure in a row, up to 12 h, +-20 %. Kept in the file, so restarting doesn't retry at once.
RETRY_FIRST = 3600
RETRY_MAX = 12 * 3600
RETRY_JITTER = 0.20
MAX_PER_HOUR = 100_000   # sanity cap on any single counter
PROVIDER = "opencode"

_lock = threading.Lock()
_sending = threading.Event()
_last_try = 0.0


def utc_day(ts: float | None = None) -> str:
    return datetime.fromtimestamp(time.time() if ts is None else ts, timezone.utc).strftime("%Y-%m-%d")


def day_start(day: str) -> float:
    return datetime.strptime(day, "%Y-%m-%d").replace(tzinfo=timezone.utc).timestamp()


def enabled() -> bool:
    try:
        return json.loads(SETTINGS_FILE.read_text(encoding="utf-8")).get("share_usage", True) is not False
    except Exception:
        return True


def _base_url() -> str:
    # For local testing only: OPENHOP_USAGE_URL=http://127.0.0.1:8787/api/usage/day (never https elsewhere).
    url = os.environ.get("OPENHOP_USAGE_URL", "")
    if url.startswith("http://127.0.0.1:") or url.startswith("http://localhost:"):
        return url
    return USAGE_URL


# ------------------------------------------------------------------------------------------------- local file

def _read(path: Path | None = None) -> dict:
    try:
        data = json.loads((path or USAGE_FILE).read_text(encoding="utf-8"))
        if isinstance(data, dict):
            return data
    except Exception:
        pass
    return {}


def _write(data: dict, path: Path | None = None) -> None:
    path = path or USAGE_FILE
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(data, separators=(",", ":")), encoding="utf-8")
    os.replace(tmp, path)


def _inst(data: dict) -> str:
    inst = str(data.get("inst") or "")
    if len(inst) != 32 or any(c not in "0123456789abcdef" for c in inst):
        inst = secrets.token_hex(16)
        data["inst"] = inst
    return inst


def _prune(data: dict, now: float) -> None:
    oldest = utc_day(now - KEEP_DAYS * 86400)
    days = data.get("days") or {}
    for day in [d for d in days if d < oldest]:
        days.pop(day, None)
    data["sent"] = sorted(d for d in (data.get("sent") or []) if d >= oldest)


def note(event: str, mode: str = "", n: int = 1, back_in: float | None = None, now: float | None = None,
         path: Path | None = None) -> None:
    """Count one event for the current UTC hour. Never raises (the guard must keep running)."""
    if event not in EVENTS or n <= 0:
        return
    try:
        now = time.time() if now is None else now
        hour = datetime.fromtimestamp(now, timezone.utc).hour
        with _lock:
            data = _read(path)
            _inst(data)
            data.setdefault("first", utc_day(now))
            day = data.setdefault("days", {}).setdefault(utc_day(now), {})
            arr = day.setdefault("h", {}).setdefault(event, [0] * 24)
            arr[hour] = min(MAX_PER_HOUR, int(arr[hour]) + int(n))
            if event == "hop" and mode in MODES:
                modes = day.setdefault("modes", {})
                modes[mode] = min(MAX_PER_HOUR, int(modes.get(mode, 0)) + int(n))
            if event == "spent" and back_in is not None and back_in > 0:
                label = next(lbl for lim, lbl in BACK_BUCKETS if back_in <= lim)
                back = day.setdefault("back", {})
                back[label] = min(MAX_PER_HOUR, int(back.get(label, 0)) + 1)
            _prune(data, now)
            _write(data, path)
    except Exception:
        pass


# ------------------------------------------------------------------------------------------------- messages

_MSG_SQL = """
SELECT session_id, json_extract(data, '$.model.providerID'), json_extract(data, '$.time.completed'),
       json_extract(data, '$.tokens.input'), json_extract(data, '$.tokens.output')
FROM session_message
WHERE time_updated >= ? AND json_type(data, '$.tokens') = 'object'
"""


def _num(v) -> int:
    try:
        n = int(v or 0)
        return n if n > 0 else 0
    except Exception:
        return 0


def messages_of_day(day: str, db: Path | None = None) -> dict:
    """{"msgs": [24], "chats": n, "max_chats_hour": n, "tok": n} for OpenCode Zen (free) answers of that UTC day.
    Only counts: no ids, no text."""
    start = int(day_start(day) * 1000)
    end = start + 86_400_000
    out = {"msgs": [0] * 24, "chats": 0, "max_chats_hour": 0, "tok": 0}
    path = Path(db) if db else opencode_db_path()
    if not path.is_file():
        return out
    chats: set = set()
    per_hour: list[set] = [set() for _ in range(24)]
    conn = sqlite3.connect(f"{path.resolve().as_uri()}?mode=ro", uri=True, timeout=2.0)
    try:
        conn.execute("PRAGMA query_only = ON")
        for sid, prov, done, t_in, t_out in conn.execute(_MSG_SQL, (start,)):
            done = _num(done)
            if prov != PROVIDER or not (start <= done < end):
                continue
            h = (done - start) // 3_600_000
            out["msgs"][h] += 1
            out["tok"] += _num(t_in) + _num(t_out)
            chats.add(sid)
            per_hour[h].add(sid)
    finally:
        conn.close()
    out["chats"] = len(chats)
    out["max_chats_hour"] = max(len(s) for s in per_hour)
    return out


# ------------------------------------------------------------------------------------------------- summary + upload

def summary(data: dict, day: str, db: Path | None = None) -> dict | None:
    """The body sent for one finished UTC day, or None when nothing happened that day."""
    d = (data.get("days") or {}).get(day) or {}
    hours = {k: [int(x) for x in v][:24] for k, v in (d.get("h") or {}).items() if k in EVENTS}
    try:
        m = messages_of_day(day, db)
    except Exception:
        m = {"msgs": [0] * 24, "chats": 0, "max_chats_hour": 0, "tok": 0}
    if not any(sum(v) for v in hours.values()) and not sum(m["msgs"]):
        return None
    return {
        "inst": _inst(data),
        "day": day,
        "h": hours,
        "modes": {k: int(v) for k, v in (d.get("modes") or {}).items() if k in MODES},
        "back": {k: int(v) for k, v in (d.get("back") or {}).items()},
        "msgs": m["msgs"],
        "chats": m["chats"],
        "max_chats_hour": m["max_chats_hour"],
        "tok": m["tok"],
        **_ads_of_day(day),
    }


def _ads_of_day(day: str) -> dict:
    """{"ads": [ids]} for the ads this PC showed that day (approximate views for advertisers), or {}."""
    try:
        import notices
        ids = notices.ads_seen_on(day)
        orders = notices.ad_orders_seen_on(day)
    except Exception:
        ids, orders = [], []
    if not ids:
        return {}
    try:
        lang = "es" if notices.spanish() else "en"   # views per language for advertisers
    except Exception:
        lang = ""
    result = {"ads": ids}
    if lang:
        result["lang"] = lang
    if orders:
        result["ad_orders"] = orders
    return result


def _post(body: dict, timeout: float = 15.0) -> tuple[int, dict]:
    req = urllib.request.Request(
        _base_url(), data=json.dumps(body, separators=(",", ":")).encode("utf-8"), method="POST",
        headers={"User-Agent": f"openhop/{VERSION}", "Content-Type": "application/json", "Accept": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.status, json.loads(resp.read(4096).decode("utf-8") or "{}")
    except urllib.error.HTTPError as exc:
        try:
            return exc.code, json.loads(exc.read(4096).decode("utf-8") or "{}")
        except Exception:
            return exc.code, {}


def retry_wait(fails: int, rand: float | None = None) -> float:
    """Seconds to wait after `fails` failed sends in a row: 1, 2, 4, 8 h, then 12 h; +-20 %."""
    if fails <= 0:
        return 0.0
    base = min(RETRY_MAX, RETRY_FIRST * 2 ** min(fails - 1, 10))
    r = random.random() if rand is None else rand
    return base * (1 - RETRY_JITTER + 2 * RETRY_JITTER * r)


def _note_result(ok: bool, now: float, path: Path | None) -> None:
    with _lock:
        fresh = _read(path)
        if ok:
            fresh.pop("fails", None)
            fresh.pop("retry_at", None)
        else:
            fails = int(fresh.get("fails") or 0) + 1
            fresh["fails"] = fails
            fresh["retry_at"] = int(now + retry_wait(fails))
        _write(fresh, path)


def send_pending(now: float | None = None, path: Path | None = None, db: Path | None = None) -> int:
    """Send every finished day (up to SEND_DAYS back) not sent yet. Returns how many were sent."""
    if not enabled():
        return 0
    now = time.time() if now is None else now
    today = utc_day(now)
    with _lock:
        data = _read(path)
        _inst(data)
        _write(data, path)
    retry_at = float(data.get("retry_at") or 0)
    # Waiting after a failure (a clock moved backwards never makes it wait longer than RETRY_MAX).
    if now < retry_at and retry_at - now <= RETRY_MAX * (1 + RETRY_JITTER):
        return 0
    first = str(data.get("first") or today)
    sent = set(data.get("sent") or [])
    todo = []
    for back in range(SEND_DAYS, 0, -1):
        day = utc_day(now - back * 86400)
        if day >= first and day < today and day not in sent:
            todo.append(day)
    done = 0
    for day in todo:
        body = summary(data, day, db)
        if body is not None:
            try:
                status, answer = _post(body)
            except Exception as exc:
                append_log(LOG_FILE, f"couldn't send the summary of {day} ({exc.__class__.__name__}); later")
                _note_result(False, now, path)
                break
            if status in (0, 404, 429) or status >= 500:
                # 404: a site without this endpoint yet (the app can ship before it); busy otherwise. Try later.
                append_log(LOG_FILE, f"the site can't take it now ({status}); the summary of {day} goes later")
                _note_result(False, now, path)
                break
            if data.get("fails"):
                data.pop("fails", None)
                _note_result(True, now, path)
            if status == 200:
                done += 1
            else:
                append_log(LOG_FILE, f"the site refused the summary of {day} ({status} {answer.get('code', '')})")
        with _lock:
            fresh = _read(path)
            fresh["sent"] = sorted(set(fresh.get("sent") or []) | {day})
            _prune(fresh, now)
            _write(fresh, path)
    if done:
        append_log(LOG_FILE, f"sent the anonymous summary of {done} day(s)")
    return done


def maybe_send() -> None:
    """Called from the guard loop: at most once an hour, in a background thread (never blocks the guard)."""
    global _last_try
    now = time.time()
    if now - _last_try < SEND_EVERY or _sending.is_set():
        return
    _last_try = now
    _sending.set()

    def run() -> None:
        try:
            send_pending()
        except Exception as exc:
            append_log(LOG_FILE, f"summary error: {exc}")
        finally:
            _sending.clear()

    threading.Thread(target=run, name="openhop-usage", daemon=True).start()
