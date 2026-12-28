"""Offline: the hidden IP-test chat (ip_probe.check_ip) and how zen_guard uses it. Fake LOCALAPPDATA, fake
OpenCode database, fake 'opencode' CLI (python running a script called 'run' in the test chat's folder).
usage: python tools\\test_ip_probe.py <scratch dir>"""
import json
import os
import sqlite3
import sys
import time
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8", errors="replace")
SRC =Path(__file__).resolve().parent.parent / "src"
fake = Path(sys.argv[1]) / "fake_localappdata_ipprobe"
(fake / "openhop" / "guard").mkdir(parents=True, exist_ok=True)
for f in ("app_settings.json", "guard/ip_probe.json"):
    (fake / "openhop" / f).unlink(missing_ok=True)
os.environ["LOCALAPPDATA"] = str(fake)
sys.path.insert(0, str(SRC))
import ip_probe as ip  # noqa: E402
import zen_guard as g  # noqa: E402

assert str(ip.STATE_FILE).startswith(str(fake)) and str(g.GUARD_LOG_FILE).startswith(str(fake))
res = []


def check(name, ok, detail=""):
    res.append(bool(ok))
    print(("PASS " if ok else "FAIL ") + name + (f"  [{detail}]" if detail else ""))


# ---- fake OpenCode database
DB = fake / "opencode.db"
DB.unlink(missing_ok=True)
con = sqlite3.connect(DB)
con.execute("CREATE TABLE session_v2 (id TEXT, title TEXT, directory TEXT, agent TEXT, model TEXT, "
            "time_archived INTEGER, parent_id TEXT, time_updated INTEGER)")
con.execute("CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, seq INTEGER, time_created INTEGER, "
            "time_updated INTEGER, data TEXT)")
con.execute("INSERT INTO session_v2 VALUES ('ses_user1','My work','C:\\\\x','build',?,NULL,NULL,1)",
            (json.dumps({"providerID": "opencode", "id": "deepseek-v4.1-flash-free", "variant": "default"}),))
con.commit()
con.close()
ip.opencode_db_path = lambda: DB

# ---- fake CLI: `python run <args>` in the test chat's folder. Mode from FAKE_MODE: works | spent | silent | other
ip.PROBE_DIR.mkdir(parents=True, exist_ok=True)
(ip.PROBE_DIR / "run").write_text(r'''
import json, os, sqlite3, sys, time
a = sys.argv[1:]
sid = a[a.index("--session") + 1] if "--session" in a else "ses_probe%d" % int(time.time() * 1000)
with open(os.environ["FAKE_ARGS"], "a", encoding="utf-8") as f:
    f.write(json.dumps(a) + "\n")
print(json.dumps({"type": "start", "sessionID": sid}), flush=True)
mode = os.environ["FAKE_MODE"]
time.sleep(1.5)
now = int(time.time() * 1000)
if mode == "works":
    data = {"content": [{"type": "text", "text": "ok"}], "tokens": {"output": 1}}
elif mode in ("spent", "spent_same"):
    data = {"content": [], "error": {"type": "provider.free-limit", "retryAfterMs": int(os.environ["FAKE_BACK_MS"]) - now}}
elif mode == "other":
    data = {"content": [], "error": {"type": "provider.auth", "message": "bad key"}}
else:
    data = None
if data is not None:
    c = sqlite3.connect(os.environ["FAKE_DB"])
    c.execute("INSERT INTO session_message VALUES (?,?,?,?,?,?,?)", ("m%d" % now, sid, "assistant", now, now, now, json.dumps(data)))
    c.commit(); c.close()
time.sleep(60)   # the real CLI stays open: openhop has to stop it
''', encoding="utf-8")
ARGS = fake / "fake_args.txt"
ARGS.unlink(missing_ok=True)
os.environ.update(FAKE_DB=str(DB), FAKE_ARGS=str(ARGS))
ip.find_opencode_cli = lambda: sys.executable
MODEL = "opencode/deepseek-v4.1-flash-free"


def run(mode, ip_addr="1.1.1.1", back_ms=None, wait=12):
    os.environ["FAKE_MODE"] = mode
    os.environ["FAKE_BACK_MS"] = str(back_ms or int((time.time() + 3 * 3600) * 1000))
    t = time.time()
    v, note = ip.check_ip(MODEL, ip=ip_addr, wait=wait)
    return v, note, time.time() - t


def calls():
    return [json.loads(x) for x in ARGS.read_text(encoding="utf-8").splitlines()] if ARGS.is_file() else []


v, note, took = run("works")
c = calls()
st = ip._load()
check("IP answers -> works, quickly", v == "works" and took < 8, f"{v} {note} {took:.1f}s")
check("first test makes a NEW archived chat, same model, our message", "--archived" in c[0] and "--session" not in c[0]
      and c[0][c[0].index("--model") + 1] == MODEL and c[0][-1] == ip.MESSAGE, str(c[0]))
check("its id is remembered as one of openhop's test chats", st.get("sid", "").startswith("ses_probe")
      and ip.test_chats() == [st["sid"]], str(st))
first = st["sid"]

v, note, took = run("spent", ip_addr="2.2.2.2")
c = calls()
check("used-up IP -> spent, with when it comes back", v == "spent" and "back around" in note, f"{v} {note}")
check("second test reuses the same test chat", c[-1][c[-1].index("--session") + 1] == first, str(c[-1]))

back = int((time.time() + 5 * 3600) * 1000)
v1, _, _ = run("spent", ip_addr="3.3.3.3", back_ms=back)
v2, note2, _ = run("spent", ip_addr="4.4.4.4", back_ms=back)
check("two different IPs, same 'back at' -> it's the test chat's own limit: unknown", v1 == "spent" and v2 == "unknown"
      and "test chat itself" in note2, f"{v1} {v2} {note2}")
run("works")
c = calls()
check("...and the next test makes a new test chat", "--archived" in c[-1] and "--session" not in c[-1], str(c[-1]))
check("both test chats are known as openhop's", len(ip.test_chats()) == 2 and first in ip.test_chats())

v, note, took = run("silent", wait=5)
check("no answer -> unknown (send 'continue' as before)", v == "unknown", f"{v} {note} {took:.1f}s")
v, note, _ = run("other")
check("another error -> unknown", v == "unknown" and "auth" in note, f"{v} {note}")
check("no model -> unknown, nothing started", ip.check_ip("", "x")[0] == "unknown")

st = ip._load()
st["count"] = ip.MAX_MESSAGES
ip._save(st)
run("works")
check("after MAX_MESSAGES a new test chat is made", "--session" not in calls()[-1])
st = ip._load()
st["day"] = "2000-01-01"
ip._save(st)
run("works")
check("new UTC day -> new test chat", "--session" not in calls()[-1])

try:
    import psutil
    time.sleep(1.0)
    # only the fake CLI (this Python): an openhop in use on this PC sends the same message with the real one
    left = [p.pid for p in psutil.process_iter(["cmdline"])
            if (cmd := p.info.get("cmdline") or [])[-1:] == [ip.MESSAGE] and "python" in Path(cmd[0]).name.lower()]
    check("the CLI processes were stopped", not left, str(left))
except Exception as exc:
    print("skip process check:", exc)

# ---------------------------------------------------------------- zen_guard side
import auto_resume  # noqa: E402

sent = []
auto_resume.is_auto_resume_enabled = lambda: True
auto_resume.clear_opencode_free_limit = lambda: 0
auto_resume.resume_active_session = lambda sids=None: (sent.append(list(sids or [])), (True, "sent"))[1]
g.time.sleep = lambda s: None
verdicts = []
ip.check_ip = lambda model, ip="", wait=0: (verdicts.append(model), (VERDICT, "note"))[1]
g._save_state = lambda st: None


def dispatch():
    st = {"pending": {"ses_user1": 1}, "resumed": {}, "last_ok_hop": time.time(), "current": "5.5.5.5"}
    g._dispatch_auto_resume(st)
    return st


import chat_handoff  # noqa: E402
chat_handoff.opencode_db_path = lambda: DB

VERDICT = "spent"
st = dispatch()
check("spent: the user's chats get NO 'continue'", sent == [], str(sent))
check("spent: they stay waiting for the next IP", "ses_user1" in st["pending"] and not st["resumed"])
check("spent: the guard knows this IP is used up", g._ip_known_spent(st))
check("the test used the waiting chat's model", verdicts[-1] == "opencode/deepseek-v4.1-flash-free", str(verdicts))
st["last_ok_hop"] += 30
check("...until a newer IP is set", not g._ip_known_spent(st))

VERDICT = "works"
st = dispatch()
check("works: 'continue' sent once to the waiting chat", sent == [["ses_user1"]] and "ses_user1" in st["resumed"], str(sent))
check("works: not marked used up", not g._ip_known_spent(st))
VERDICT = "unknown"
sent.clear()
dispatch()
check("unknown: 'continue' sent as before", sent == [["ses_user1"]])

(fake / "openhop" / "app_settings.json").write_text('{"test_ip_first": false}', encoding="utf-8")
VERDICT = "spent"
sent.clear()
n = len(verdicts)
dispatch()
check("setting off: no test, 'continue' straight away", sent == [["ses_user1"]] and len(verdicts) == n)
(fake / "openhop" / "app_settings.json").unlink()

# ---- an address that comes back very soon is waited for, not skipped
BACK = [0.0]
ip.last_back_at = lambda: BACK[0]
VERDICT = "spent"
sent.clear()
BACK[0] = time.time() + 600
st = dispatch()
check("spent, back in 10 min: look for the next address (as before)", g._ip_known_spent(st)
      and "wait_back_until" not in st and sent == [], str(st))
BACK[0] = time.time() + 60
st = dispatch()
check("spent, back in 1 min: wait for it instead of skipping it", not g._ip_known_spent(st)
      and 60 < st.get("wait_back_until", 0) - time.time() <= 60 + g.BACK_MARGIN_SECONDS + 1 and sent == [], str(st))
BACK[0] = 0.0

# ---- "new IPs" in the app and the ranking = addresses that really worked, not every address tried
st = {"pending": {}, "resumed": {}, "last_ok_hop": 100.0, "good_hops": 5}
VERDICT = "spent"
g._dispatch_auto_resume(st)
check("count: a used-up address doesn't count", st["good_hops"] == 5, str(st))
VERDICT = "works"
g._dispatch_auto_resume(st)
g._dispatch_auto_resume(st)   # more chats hit the limit around the same IP change: tested again, same address
check("count: an address that answered counts once", st["good_hops"] == 6, str(st))
st["last_ok_hop"] = 200.0
VERDICT = "unknown"
g._dispatch_auto_resume(st)
check("count: untested address counts for now", st["good_hops"] == 7 and st.get("good_unverified") == 200.0, str(st))
st.update(last_hop=200, failed_hops=0)
g._note_wall(st, 210)
check("count: ...and is taken back if the limit comes back right after it", st["good_hops"] == 6, str(st))
st = {"hops": 700}
g._backfill_good_hops(st)
check("count: older state gets an estimate once (never more than the addresses tried)", 0 <= st["good_hops"] <= 700)

# ---- archived chats (test runs, or put away by the user) never get 'continue'
con = sqlite3.connect(DB)
con.execute("INSERT INTO session_v2 VALUES ('ses_arch1','openhop proxy test','C:\\\\t','build',NULL,1700000000000,NULL,1)")
con.commit()
con.close()
g.opencode_db_path = lambda: DB
st = {"pending": {"ses_user1": 1, "ses_arch1": 1}, "resumed": {}, "last_ok_hop": time.time()}
check("an archived chat that hit the limit gets no 'continue', the user's chat does",
      g._resumable(st) == ["ses_user1"], str(g._resumable(st)))
g.opencode_db_path = lambda: fake / "missing.db"
check("database unreadable -> nobody is left out", sorted(g._resumable(st)) == ["ses_arch1", "ses_user1"])
g.opencode_db_path = lambda: DB

# ---- opencode.log: the test chat's own limit errors are not the user's chats hitting the limit
LOG = fake / "opencode.log"
probe_sid = ip.test_chats()[0] if ip.test_chats() else "ses_probeX"
ip.test_chats = lambda: [probe_sid]
g.OPENCODE_LOG_FILE = LOG
LOG.write_text("start\n", encoding="utf-8")
state = {"offset": LOG.stat().st_size}
with LOG.open("a", encoding="utf-8") as f:
    f.write(f"ERROR service=llm sessionID={probe_sid} error=Free usage limit reached status=429\n")
wall, sessions = g._read_new_log_bytes(state)
check("only the test chat hit the limit -> no wall from the log", not wall and sessions == [], f"{wall} {sessions}")
with LOG.open("a", encoding="utf-8") as f:
    f.write(f"ERROR service=llm sessionID={probe_sid} error=Free usage limit reached status=429\n")
    f.write("ERROR service=llm sessionID=ses_user1 error=Free usage limit reached status=429\n")
wall, sessions = g._read_new_log_bytes(state)
check("a user's chat hit it too -> wall, only that chat listed", wall and sessions == ["ses_user1"], f"{wall} {sessions}")
with LOG.open("a", encoding="utf-8") as f:
    f.write("ERROR service=provider status=429 too many requests\n")
wall, sessions = g._read_new_log_bytes(state)
check("a limit line with no chat -> still a wall (as before)", wall and sessions == [], f"{wall} {sessions}")

# ---- chats nobody uses any more get no new IPs and no 'continue' (4.1.0: they were helped for days)
NOW = time.time()
ms = lambda hours_ago: int((NOW - hours_ago * 3600) * 1000)   # noqa: E731
LIMIT = json.dumps({"outcome": "failed", "error": {"type": "provider.free-limit"}})
con = sqlite3.connect(DB)
for sid in ("ses_old", "ses_fresh", "ses_worked"):
    con.execute("INSERT INTO session_v2 VALUES (?,'x','C:\\\\x','build',NULL,NULL,NULL,1)", (sid,))
rows = [
    # left weeks ago: only openhop's 'continue' (and its failures) since
    ("ses_old", "user", ms(300), json.dumps({"text": "build my site"})),
    ("ses_old", "idle", ms(299), json.dumps({"outcome": "succeeded"})),
    ("ses_old", "user", ms(0.1), json.dumps({"text": "continue", "files": []})),
    ("ses_old", "idle", ms(0.1), LIMIT),
    # the user wrote 10 minutes ago and hit the limit
    ("ses_fresh", "user", ms(0.17), json.dumps({"text": "fix the bug"})),
    ("ses_fresh", "idle", ms(0.16), LIMIT),
    # typed 5 h ago, but a 'continue' an hour ago let it work: still in use
    ("ses_worked", "user", ms(5), json.dumps({"text": "long task"})),
    ("ses_worked", "user", ms(1), json.dumps({"text": "continue", "files": []})),
    ("ses_worked", "idle", ms(0.9), json.dumps({"outcome": "succeeded"})),
    ("ses_worked", "idle", ms(0.05), LIMIT),
]
for i, (sid, typ, t, data) in enumerate(rows):
    con.execute("INSERT INTO session_message VALUES (?,?,?,?,?,?,?)", (f"st{i}", sid, typ, 1000 + i, t, t, data))
con.commit()
con.close()
check("stale: only the chat left long ago counts as unused (no messages at all -> kept)",
      g._stale_chats(["ses_old", "ses_fresh", "ses_worked", "ses_user1"], NOW) == {"ses_old"},
      str(g._stale_chats(["ses_old", "ses_fresh", "ses_worked", "ses_user1"], NOW)))
st = {"pending": {"ses_old": 1, "ses_fresh": 1, "ses_worked": 1}, "resumed": {}, "last_ok_hop": NOW}
check("stale: the old chat gets no 'continue', the ones in use do",
      sorted(g._resumable(st)) == ["ses_fresh", "ses_worked"], str(g._resumable(st)))
logged_stale = []
_al, g.append_log = g.append_log, (lambda f, msg: logged_stale.append(msg))
g._stale_checked = 0.0
st = {"pending": {"ses_old": 1}, "next_address_at": 5, "probe_spent": 3.0}
g._forget_stale_waiting(st, NOW)
check("stale: an old chat stops waiting, and with none left openhop stops looking for addresses",
      st["pending"] == {} and "next_address_at" not in st and "probe_spent" not in st and logged_stale, str(st))
st = {"pending": {"ses_fresh": 1}}
g._stale_checked = 0.0
g._forget_stale_waiting(st, NOW)
check("stale: a chat in use keeps waiting", st["pending"] == {"ses_fresh": 1}, str(st))
g.append_log = _al
g._stale_checked = 0.0

# ---- the guard's main loop, tick by tick: used-up IPs (found by the test chat) -> next address; works -> stop
clock = [1_800_000_000.0]
g.time.time = lambda: clock[0]
ticks = [0]
MAX_TICKS = [14]


class Stop(Exception):
    pass


def fake_sleep(s):
    ticks[0] += 1
    if ticks[0] > MAX_TICKS[0]:
        raise Stop
    clock[0] += s


g.time.sleep = fake_sleep
g.acquire_mutex = lambda name: object()
g.find_warp_cli = lambda: "warp-cli"
for name in ("_rescue_stuck_at_start", "_auto_tor_back", "_vpn_wait_check", "_end_pause", "_turbo_check_current",
             "_heartbeat", "_prefetch_tor"):
    setattr(g, name, lambda *a, **k: None)
g._auto_tor_when_ready = lambda *a, **k: False
g._auto_tor = lambda *a, **k: False
g._maintenance_block = lambda: False
g._egress_mode = lambda: "warp"
g._hops_max = lambda *a: g.FAILED_HOPS_MAX
g._read_new_log_bytes = lambda st: (False, [])
g.ensure_dirs = lambda: None
g.append_log = lambda f, msg: logged.append(msg)
logged, rotations = [], []
answers_seq = ["spent", "spent", "works"]


def fake_rotate(st, warp_bin, fresh=False, resume=True):
    now = int(clock[0])
    st["last_hop"] = now
    st["last_ok_hop"] = clock[0]
    rotations.append(now)
    global VERDICT
    VERDICT = answers_seq.pop(0) if answers_seq else "works"
    g._dispatch_auto_resume(st)


g._rotate = fake_rotate
t0 = clock[0]
STATE = {"pending": {"ses_user1": int(t0)}, "resumed": {}, "last_hop": int(t0) - 20, "last_ok_hop": t0 - 20,
         "probe_spent": t0 - 20, "failed_hops": 0, "current": "6.6.6.6", "offset": 0, "good_hops": 0}
g._load_state = lambda: STATE
sent.clear()
try:
    g.main()
except Stop:
    pass
check("main loop: used-up IP -> next address, twice, then it works -> stops rotating", len(rotations) == 3,
      f"{len(rotations)} rotations; log: {logged[-6:]}")
check("main loop: 'continue' only once, after the IP that works", sent == [["ses_user1"]], str(sent))
gaps = [b - a for a, b in zip(rotations, rotations[1:])]
check("main loop: no faster than one new address every ~12 s", all(x >= g.HUNT_GAP_SECONDS for x in gaps), str(gaps))
check("main loop: the chat is no longer waiting", "ses_user1" not in STATE["pending"], str(STATE["pending"]))
check("main loop: 3 addresses tried, 1 counted as a new IP that worked", STATE.get("good_hops") == 1, str(STATE.get("good_hops")))

# ---- main loop: the new address is used up but back in 60 s -> wait, test it again, then 'continue' (no hopping)
probe_answers = ["spent", "works"]
tests_at = []


def fake_check(model, ip="", wait=0):
    tests_at.append(clock[0])
    v = probe_answers.pop(0) if probe_answers else "works"
    if v == "spent":
        BACK[0] = clock[0] + 60
    return v, "note"


ip.check_ip = fake_check
answers_seq.clear()
rotations.clear()
logged.clear()
sent.clear()
ticks[0] = 0
MAX_TICKS[0] = 200
t0 = clock[0]
STATE.clear()
STATE.update({"pending": {"ses_user1": int(t0)}, "resumed": {}, "last_hop": int(t0) - 20, "last_ok_hop": t0 - 20,
              "probe_spent": t0 - 20, "failed_hops": 0, "current": "7.7.7.7", "offset": 0})
try:
    g.main()
except Stop:
    pass
check("wait: only one new address, no hopping while it comes back", len(rotations) == 1,
      f"{len(rotations)} rotations; log: {logged[-6:]}")
check("wait: tested again once the time was up (>= 60 s later)", len(tests_at) == 2 and tests_at[1] - tests_at[0] >= 60,
      str([round(t - t0) for t in tests_at]))
check("wait: then 'continue' once to the waiting chat", sent == [["ses_user1"]], str(sent))
check("wait: nothing left waiting", "wait_back_until" not in STATE and "ses_user1" not in STATE["pending"], str(STATE))

# ---- main loop: the test chat found the IP used up, but no chat is waiting any more -> no next address
rotations.clear()
logged.clear()
ticks[0] = 0
MAX_TICKS[0] = 30
t0 = clock[0]
STATE.clear()
STATE.update({"pending": {}, "resumed": {}, "last_hop": int(t0) - 20, "last_ok_hop": t0 - 20,
              "probe_spent": t0 - 20, "failed_hops": 1, "current": "8.8.8.8", "offset": 0})
try:
    g.main()
except Stop:
    pass
check("nobody waiting: a used-up IP doesn't start a hunt for the next one", rotations == [] and "probe_spent" not in STATE,
      f"{len(rotations)} rotations; log: {logged[-4:]}")

print(f"{sum(res)}/{len(res)} passed")
sys.exit(0 if all(res) else 1)
