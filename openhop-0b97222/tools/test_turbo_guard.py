"""Isolated tests for Turbo inside the guard (src/zen_guard.py). Offline, everything mocked, temp LOCALAPPDATA.

    python tools\\test_turbo_guard.py

Never touches WARP, Tor, OpenCode or the real openhop folder.
"""
from __future__ import annotations

import json
import os
import sys
import tempfile
import time
from pathlib import Path

TMP = Path(tempfile.mkdtemp(prefix="openhop-turbo-guard-"))
os.environ["LOCALAPPDATA"] = str(TMP)
os.environ["XDG_DATA_HOME"] = str(TMP)
sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "src"))
os.environ.pop("OPENHOP_TURBO", None)

import turbo  # noqa: E402
import zen_guard as g  # noqa: E402

assert str(g.GUARD_LOG_FILE).startswith(str(TMP)) and str(turbo.TURBO_FILE).startswith(str(TMP))

passed = failed = 0


def check(name: str, cond: bool, extra: str = "") -> None:
    global passed, failed
    if cond:
        passed += 1
        print(f"  ok   {name}")
    else:
        failed += 1
        print(f"  FAIL {name} {extra}")


def log_text() -> str:
    try:
        return g.GUARD_LOG_FILE.read_text(encoding="utf-8")
    except OSError:
        return ""


def list_on_server(*addrs: str) -> None:
    """Pretend these exits are on the shared list (as if just downloaded)."""
    st = turbo._state()
    now = time.time()
    day = turbo.utc_day(now)
    for a in addrs:
        st["entries"][turbo.key(day, a)] = [day, "w", int(now * 1000)]
    st["synced"] = st["last_ok"] = now
    turbo._save(st)


def egress(mode: str) -> None:
    from ouc_common import LANE_DIR
    LANE_DIR.mkdir(parents=True, exist_ok=True)
    (LANE_DIR / "egress_mode.json").write_text(json.dumps({"mode": mode}), encoding="utf-8")


g.GUARD_LOG_FILE.parent.mkdir(parents=True, exist_ok=True)
calls: list = []
turbo.report_hit = lambda mode, ip, **k: (calls.append(("report", mode, ip)), (True, "listed"))[1]
turbo.sync = lambda mode, **k: (calls.append(("sync", mode)), True)[1]

print("_is_burnt")
LISTED = "2a09:bac5:5c48:1c3::2d:bd"
list_on_server(LISTED, "185.220.101.4")
st = g._default_state()
check("shared-listed address counts as used up", g._is_burnt(st, LISTED))
check("same /64 too", g._is_burnt(st, "2a09:bac5:5c48:1c3::1"))
check("other address isn't", not g._is_burnt(st, "2a09:bac5:5c48:1c4::1"))
g._is_burnt(st, LISTED)
check("logged once", log_text().count("Turbo: 2a09:bac5:5c48:1c3::2d:bd") == 1, log_text())
check("skip counted once", turbo.status()["skipped_today"] == 1, str(turbo.status()))
turbo.SETTINGS_FILE.write_text(json.dumps({"turbo": False}), encoding="utf-8")
check("Turbo off -> only this PC's own list counts", not g._is_burnt(st, "185.220.101.4"))
turbo.SETTINGS_FILE.write_text(json.dumps({"turbo": True}), encoding="utf-8")

print("WARP rotation")
egress("warp")
hops = iter(["2a09:bac5:5c48:1c3::99", "2a09:bac5:aaaa:1::5"])   # 1st is on the shared list
g.hop_once = lambda warp_bin: next(hops, "")
g.get_egress_v6 = lambda timeout=6.0: "2a09:bac5:1111:2::7"
g.get_warp_local_v6 = lambda: ""
g.warp_path_leaking = lambda max_age=60: False
resumed: list = []
g._dispatch_auto_resume = lambda state: resumed.append(1)
calls.clear()
st = g._default_state()
g._rotate(st, "warp-cli")
check("reported the used-up exit before hopping", calls and calls[0] == ("report", "warp", "2a09:bac5:1111:2::7"), str(calls))
check("skipped the shared-listed candidate", st.get("current") == "2a09:bac5:aaaa:1::5", str(st.get("current")))
check("'continue' sent after a real wall", resumed == [1])

print("Proactive WARP check")
g.OPENCODE_LOG_FILE = TMP / "opencode.log"
g.OPENCODE_LOG_FILE.write_text("x", encoding="utf-8")
old = time.time() - 600
os.utime(g.OPENCODE_LOG_FILE, (old, old))
g.get_egress_v6 = lambda timeout=6.0: LISTED
hops = iter(["2a09:bac5:bbbb:1::5"])
g.hop_once = lambda warp_bin: next(hops, "")
resumed.clear()
calls.clear()
st = g._default_state()
g._turbo_next_check = 0
changed = g._turbo_check_current(st, "warp-cli", int(time.time()))
check("listed + OpenCode idle -> changes address", changed and st.get("current") == "2a09:bac5:bbbb:1::5", str(st))
check("no 'continue' when no chat hit the limit", resumed == [])
check("not reported (we didn't hit the limit ourselves)", not [c for c in calls if c[0] == "report"], str(calls))
os.utime(g.OPENCODE_LOG_FILE, None)   # OpenCode busy right now
st = g._default_state()
g._turbo_next_check = 0
check("OpenCode busy -> waits", not g._turbo_check_current(st, "warp-cli", int(time.time())))
g._turbo_next_check = 0
os.utime(g.OPENCODE_LOG_FILE, (old, old))
g.get_egress_v6 = lambda timeout=6.0: "2a09:bac5:cccc:1::1"
check("not listed -> nothing", not g._turbo_check_current(g._default_state(), "warp-cli", int(time.time())))
egress("tor")
g._turbo_next_check = 0
g.get_egress_v6 = lambda timeout=6.0: LISTED
check("only in WARP mode", not g._turbo_check_current(g._default_state(), "warp-cli", int(time.time())))

print("Tor exclusions")
import tor_manager  # noqa: E402
tor_manager.tor_relay_addresses = lambda max_age=3600.0: ["185.220.101.4", "185.220.101.5", "185.220.101.6"]
st = g._default_state()
g._blacklist_add(st, "185.220.101.6")
ex = g._tor_used_up_exits(st)
check("shared-listed relay excluded, own ones last", ex == ["185.220.101.4", "185.220.101.6"], str(ex))

reads = []
load_list = turbo._load
turbo._load = lambda: reads.append(1) or load_list()
tor_manager.tor_relay_addresses = lambda max_age=3600.0: (
    [f"10.{a}.{b}.1" for a in range(40) for b in range(200)] + ["185.220.101.4"])
ex = g._tor_used_up_exits(g._default_state())
turbo._load = load_list
check("8000 Tor relays: the shared list is read once, not once per relay",
      ex == ["185.220.101.4"] and len(reads) == 1, f"{len(reads)} reads, {ex[:3]}")

print("Your VPN / WireGuard")
import wg_manager  # noqa: E402
wg_manager.list_confs = lambda: [{"name": "a.conf", "exit_ip": "185.220.101.4"}, {"name": "b.conf", "exit_ip": "5.6.7.8"}]
wg_manager.current_conf = lambda: ""
st = g._default_state()
check("WireGuard file whose server is shared-listed is skipped",
      wg_manager.next_conf([], is_burnt=lambda ip: g._is_burnt(st, ip)) == "b.conf")

print(f"\n{passed} passed, {failed} failed  (temp folder {TMP})")
sys.exit(1 if failed else 0)
