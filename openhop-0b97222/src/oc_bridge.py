"""What openhop and its plugin inside OpenCode 2.6+ tell each other (see oc_plugin.py).

When a chat hits the free limit, the plugin keeps that request waiting instead of letting it fail, and asks openhop
every couple of seconds whether to go on. Once Zen Guard has an address that works, the answer is "go" and OpenCode
repeats the same request: the chat carries on and nothing is written in it.

Two processes take part, each one writing only its own file:
- the keeper (opencode_extras.py answers the plugin) writes HOLDS_FILE: the chats waiting right now;
- the guard writes GO_FILE: when each chat was told to go on.
"""

from __future__ import annotations

import json
import os
import re
import sqlite3
import threading
import time
from pathlib import Path

from ouc_common import DEST_DIR, GUARD_DIR, GUARD_STATE_FILE, is_free_limit, is_openhop_off, opencode_db_path, ui_lang

HOLDS_FILE = GUARD_DIR / "plugin_waiting.json"
GO_FILE = GUARD_DIR / "plugin_go.json"
STOPPED_FILE = GUARD_DIR / "plugin_stopped.json"   # keeper: chats the user stopped while they waited
SEEN_FILE = GUARD_DIR / "plugin_seen.json"   # the plugin's last sign of life: the app shows whether it's working
ALIVE_SECONDS = 15          # a chat that stops asking for this long isn't waiting any more (stopped, OpenCode closed)
HOLD_MAX = 3 * 3600         # after this the chat ends with OpenCode's own message, as without the plugin
KICK_FILE = GUARD_DIR / "kick"
_SID = re.compile(r"ses_[A-Za-z0-9]{6,60}")

_lock = threading.Lock()
_holds: dict[str, dict] = {}


def _read(path: Path) -> dict:
    try:
        d = json.loads(path.read_text(encoding="utf-8"))
        return d if isinstance(d, dict) else {}
    except (OSError, ValueError):
        return {}


def _write(path: Path, data: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(f".{os.getpid()}.tmp")
    tmp.write_text(json.dumps(data), encoding="utf-8")
    for _ in range(5):   # Windows refuses the swap while the other process is reading the file
        try:
            os.replace(tmp, path)
            return
        except PermissionError:
            time.sleep(0.05)
    tmp.unlink(missing_ok=True)


# ---------------------------------------------------------------------------------------------- keeper side
def _can_help() -> bool:
    """Whether waiting makes sense: openhop on, Zen Guard on, "keep going by itself" on, and a connection it can
    change on its own (with a VPN the user picks the server)."""
    if is_openhop_off() or (DEST_DIR / "guard.disabled").is_file():
        return False
    try:
        from auto_resume import is_auto_resume_enabled
        from proxy_chain import get_egress_config
        return is_auto_resume_enabled() and get_egress_config().get("mode", "warp") != "vpn"
    except Exception:
        return False


def _test_chats() -> set[str]:
    """openhop's own chats for testing an address. They need the limit error right away, that's the answer the test is
    after: on hold, the test runs out of time and every later one queues up behind it."""
    from ip_probe import test_chats
    return set(test_chats())


def poll(sid: str, attempt: int = 0, now: float | None = None) -> str:
    """The plugin asks for a chat at the limit: 'wait', 'go' (repeat the request) or 'stop' (let it fail).

    `attempt` is OpenCode's number for this request: a new one means the last address didn't work either."""
    now = time.time() if now is None else now
    if not _SID.fullmatch(sid or ""):
        return "stop"
    ours = sid in _test_chats()   # asked every time: a new test chat's id is only known a moment after it starts
    with _lock:
        if ours:
            if _holds.pop(sid, None):
                _save_holds(now)
            return "stop"
        h = _holds.get(sid)
        if h and (h["attempt"] != attempt or now - h["beat"] > ALIVE_SECONDS):
            h = None
        if h is None:
            if not _can_help():
                return "stop"
            told = _read(STOPPED_FILE)
            if told.pop(sid, None):   # in use again
                _write(STOPPED_FILE, told)
            h = _holds[sid] = {"since": now, "beat": now, "attempt": attempt, "first": _first(sid, now)}
            _save_holds(now)
            return "wait"
        answer = "wait"
        if h.get("stop") or now - h["first"] > HOLD_MAX or not _can_help():
            answer = "stop"
        elif float(_read(GO_FILE).get(sid) or 0) >= h["since"]:
            answer = "go"
        elif _refused(sid) >= h["since"]:
            answer = "stop"   # OpenCode refuses this chat on addresses that work: waiting won't help it
        if answer == "wait":
            if now - h["beat"] >= 4:   # the guard only needs to know it's still there
                h["beat"] = now
                _save_holds(now)
        else:
            _holds.pop(sid, None)
            _ended[sid] = (now, h["first"]) if answer == "go" else (0.0, now)
            _save_holds(now)
        return answer


def _refused(sid: str) -> float:
    r = (_read(GUARD_STATE_FILE).get("refused") or {}).get(sid)
    return float(r.get("at") or 0) if isinstance(r, dict) and r.get("held") else 0.0


_ended: dict[str, tuple[float, float]] = {}


def _first(sid: str, now: float) -> float:
    """When this wait really began: a chat sent on that comes straight back is still the same wait."""
    at, first = _ended.get(sid, (0.0, now))
    return first if now - at < 180 else now


def _save_holds(now: float) -> None:
    for sid in [s for s, h in _holds.items() if now - h["beat"] > ALIVE_SECONDS]:
        _holds.pop(sid)
    _write(HOLDS_FILE, _holds)


def stop(sid: str, ended: bool = False) -> None:
    """The user stopped a chat that was on hold, with the bar's button or (ended=True) with OpenCode's own. It isn't
    kept waiting any longer, and openhop doesn't carry it on later either."""
    now = time.time()
    with _lock:
        if sid not in _holds:
            return
        told = {s: t for s, t in _read(STOPPED_FILE).items() if isinstance(t, (int, float)) and now - t < 86400}
        told[sid] = now
        _write(STOPPED_FILE, told)
        if ended:
            _holds.pop(sid)
            _save_holds(now)
        else:
            _holds[sid]["stop"] = True


def new_address() -> None:
    """The bar's "New IP": the guard does it, like the app's own button for stopped chats."""
    GUARD_DIR.mkdir(parents=True, exist_ok=True)
    KICK_FILE.write_text(str(time.time()), encoding="utf-8")
    if waiting():
        return   # it's already looking for one; ending the pause is enough
    ASK_FILE.write_text(str(time.time()), encoding="utf-8")


ASK_FILE = GUARD_DIR / "new_address"   # read by the guard's loop

_seen_at = 0.0


def seen(version: str) -> None:
    """Remember that the plugin is running (at most once a minute)."""
    global _seen_at
    if time.time() - _seen_at >= 60:
        _seen_at = time.time()
        _write(SEEN_FILE, {"at": _seen_at, "opencode": version[:40]})


# ---------------------------------------------------------------------------------------------- guard side
def waiting(now: float | None = None) -> dict[str, float]:
    """{chat: since when} of the chats the plugin is keeping on hold right now."""
    now = time.time() if now is None else now
    told = _read(GO_FILE)
    ours = _test_chats()
    out = {}
    for sid, h in _read(HOLDS_FILE).items():
        if sid in ours:
            continue
        try:
            if now - float(h["beat"]) <= ALIVE_SECONDS + 5 and float(told.get(sid) or 0) < float(h["since"]):
                out[sid] = float(h["since"])
        except (KeyError, TypeError, ValueError):
            continue
    return out


def stopped() -> set[str]:
    """Chats the user stopped while they were on hold and hasn't used since."""
    return set(_read(STOPPED_FILE))


def let_go(sids: list[str]) -> list[str]:
    """Tell the chats on hold to go on. Returns the ones that were on hold; the others need a message instead."""
    held = waiting()
    mine = [s for s in dict.fromkeys(sids) if s in held]
    if mine:
        now = time.time()
        go = {s: t for s, t in _read(GO_FILE).items() if isinstance(t, (int, float)) and now - t < 86400}
        go.update(dict.fromkeys(mine, now))
        _write(GO_FILE, go)
    return mine


_reported: dict[str, float] = {}


def new_walls() -> list[str]:
    """Chats that reached the limit since the last call. OpenCode logs nothing while a request is on hold, so this
    is how the guard finds out."""
    held = waiting()
    fresh = [s for s, since in held.items() if _reported.get(s) != since]
    _reported.clear()
    _reported.update(held)
    return fresh


# ---------------------------------------------------------------------------------------------- the bar
def _shown() -> dict:
    """The app's switches for what openhop changes inside OpenCode: its name on the start screen, the limit card."""
    raw = _read(DEST_DIR / "app_settings.json")
    return {"brand": raw.get("desktop_brand") is not False, "hide": raw.get("hide_limit_banner") is not False,
            "lang": ui_lang()}


_closed_cache: dict = {"at": 0.0, "value": {}}


def closed_chats(now: float | None = None) -> dict[str, str]:
    """{chat: where its work goes on, or ""} for the chats that stopped because OpenCode refuses them on addresses
    that work for other chats (zen_guard._chat_refused)."""
    now = time.time() if now is None else now
    if now - _closed_cache["at"] < 4:
        return _closed_cache["value"]
    out: dict[str, str] = {}
    try:
        from chat_handoff import already_moved, root_chat
        from zen_guard import held_chats
        sids = list(held_chats(_read(GUARD_STATE_FILE), now))
        if sids:
            con = sqlite3.connect(f"file:{opencode_db_path().as_posix()}?mode=ro", uri=True, timeout=2.0)
            try:
                for sid in sids:
                    row = con.execute("SELECT data FROM session_message WHERE session_id = ? AND type IN ('assistant', "
                                      "'idle') ORDER BY seq DESC LIMIT 1", (sid,)).fetchone()
                    if row and is_free_limit(json.loads(row[0]).get("error")):   # it hasn't had an answer since
                        root = root_chat(sid)   # a sub-agent's: what the user sees is the chat above it
                        out[root] = already_moved(root)
            finally:
                con.close()
    except Exception:
        pass
    _closed_cache.update(at=now, value=out)
    return out


def move(sid: str) -> dict:
    """The bar's "Continue in a new chat"."""
    if sid not in closed_chats():
        return {"ok": False}
    from chat_handoff import continue_in_new_chat
    new, note = continue_in_new_chat(sid)
    _closed_cache["at"] = 0.0
    from ouc_common import GUARD_LOG_FILE, append_log
    append_log(GUARD_LOG_FILE, f"the user moved chat {sid[:12]}… to a new chat: {new[:12] + '… ✓' if new else note}")
    return {"ok": bool(new), "session": new}


def bar(now: float | None = None) -> dict:
    """What the bar inside OpenCode shows. Phases: off, ok, search (looking for an address), paused (all used up)."""
    now = time.time() if now is None else now
    if is_openhop_off():
        return {"phase": "off", "held": [], **_shown()}
    st = _read(GUARD_STATE_FILE)
    try:
        from proxy_chain import get_egress_config
        mode = str(get_egress_config().get("mode", "warp"))
    except Exception:
        mode = "warp"
    with _lock:
        held = [s for s, h in _holds.items() if now - h["beat"] <= ALIVE_SECONDS and not h.get("stop")]
    out = {"phase": "ok", "mode": mode, "held": held, "ip_at": int(float(st.get("last_ok_hop") or 0)),
           "closed": closed_chats(now), **_shown()}
    if held:
        tries = max(1, int(st.get("hops_max") or 1))
        out.update(phase="search", n=min(tries, int(st.get("failed_hops") or 0) + 1), max=tries)
        if float(st.get("backoff_until") or 0) > now:
            from zen_guard import free_limit_back
            out.update(phase="paused", back=time.strftime("%H:%M", time.localtime(free_limit_back(now)["at"])))
    return out
