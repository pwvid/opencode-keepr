"""The anonymous daily usage summary (src/usage_stats.py): counting, the body sent, sending once, the off switch.

    python tools/test_usage_stats.py

Nothing leaves this PC: files go to a temp folder and the "site" is a tiny local HTTP server.
"""
from __future__ import annotations

import json
import sqlite3
import sys
import tempfile
import threading
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

import usage_stats as u  # noqa: E402

passed = failed = 0


def check(name, cond, extra=""):
    global passed, failed
    if cond:
        passed += 1
        print("PASS", name)
    else:
        failed += 1
        print("FAIL", name, extra)


tmp = Path(tempfile.mkdtemp(prefix="openhop-usage-"))
f = tmp / "usage_days.json"
u.SETTINGS_FILE = tmp / "app_settings.json"
u.LOG_FILE = tmp / "usage.log"

T0 = datetime(2026, 11, 24, 3, 20, tzinfo=timezone.utc).timestamp()   # 03 UTC on the 24th
T1 = datetime(2026, 11, 24, 18, 5, tzinfo=timezone.utc).timestamp()
NEXT = datetime(2026, 11, 25, 9, 0, tzinfo=timezone.utc).timestamp()

# ---- counting
for _ in range(3):
    u.note("hop", mode="warp", now=T0, path=f)
u.note("spent", back_in=8 * 3600, now=T0, path=f)
u.note("spent", back_in=60, now=T0, path=f)
u.note("good", now=T0, path=f)
u.note("cont", n=2, now=T0, path=f)
u.note("hop", mode="tor", now=T1, path=f)
u.note("bogus", now=T1, path=f)
u.note("hop", mode="nope", now=T1, path=f)
data = json.loads(f.read_text(encoding="utf-8"))
day = data["days"]["2026-11-24"]
check("hops per UTC hour", day["h"]["hop"][3] == 3 and day["h"]["hop"][18] == 2, day["h"]["hop"])
check("modes counted (unknown mode ignored)", day["modes"] == {"warp": 3, "tor": 1}, day["modes"])
check("unknown events ignored", "bogus" not in day["h"])
check("'continue' counts each chat", day["h"]["cont"][3] == 2)
check("used-up addresses: when they come back", day["back"] == {"12h": 1, "5m": 1}, day["back"])
check("random install id", len(data["inst"]) == 32)
check("first day remembered", data["first"] == "2026-11-24")

# ---- messages from a fake OpenCode database
db = tmp / "opencode.db"
con = sqlite3.connect(db)
con.execute("CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, seq INT, time_created INT, time_updated INT, data TEXT)")
day_ms = int(datetime(2026, 11, 24, tzinfo=timezone.utc).timestamp() * 1000)


def msg(i, sid, hour, prov="opencode", t_in=100, t_out=50):
    done = day_ms + hour * 3_600_000 + 60_000
    data = {"model": {"providerID": prov, "id": "big-pickle"}, "time": {"created": done - 5000, "completed": done},
            "tokens": {"input": t_in, "output": t_out, "cache": {"read": 0, "write": 0}}}
    con.execute("INSERT INTO session_message VALUES (?,?,?,?,?,?,?)", (f"m{i}", sid, "assistant", i, done, done, json.dumps(data)))


msg(1, "s1", 3)
msg(2, "s2", 3)
msg(3, "s1", 18)
msg(4, "s3", 18, prov="anthropic")              # not the free provider: not counted
msg(5, "s1", 30)                                 # next day: not counted
con.commit()
con.close()
m = u.messages_of_day("2026-11-24", db)
check("messages per hour (free provider only)", m["msgs"][3] == 2 and m["msgs"][18] == 1 and sum(m["msgs"]) == 3, m)
check("chats and chats at once", m["chats"] == 2 and m["max_chats_hour"] == 2, m)
check("tokens", m["tok"] == 450, m["tok"])

body = u.summary(data, "2026-11-24", db)
allowed = {"inst", "day", "h", "modes", "back", "msgs", "chats", "max_chats_hour", "tok"}
check("summary has only the agreed keys", set(body) == allowed, set(body))
text = json.dumps(body)
check("no chat ids, models or message ids in it", all(x not in text for x in ("s1", "s2", "big-pickle", "m1")), text)
check("a day with nothing is not sent", u.summary(data, "2026-11-20", db) is None)

# ---- sending
got: list[dict] = []
status = {"code": 200}


class H(BaseHTTPRequestHandler):
    def do_POST(self):
        got.append({"ua": self.headers.get("User-Agent"), "body": json.loads(self.rfile.read(int(self.headers["Content-Length"])))})
        self.send_response(status["code"])
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b'{"ok":true}')

    def log_message(self, *a):
        pass


srv = HTTPServer(("127.0.0.1", 0), H)
threading.Thread(target=srv.serve_forever, daemon=True).start()
import os  # noqa: E402
os.environ["OPENHOP_USAGE_URL"] = f"http://127.0.0.1:{srv.server_address[1]}/api/usage/day"

check("today is never sent", u.send_pending(now=T1, path=f, db=db) == 0 and not got)
status["code"] = 503
check("site busy: nothing marked as sent", u.send_pending(now=NEXT, path=f, db=db) == 0 and "2026-11-24" not in json.loads(f.read_text())["sent"])
# 4.1.4: after a failure it waits (1 h, doubled per failure, up to 12 h, +-20 %), even across restarts.
st = json.loads(f.read_text())
check("busy: the wait is kept in the file", st.get("fails") == 1 and NEXT + 0.8 * 3600 <= st.get("retry_at", 0) <= NEXT + 1.2 * 3600, st)
got.clear()
status["code"] = 200
check("busy: no new request before the wait is over", u.send_pending(now=NEXT + 600, path=f, db=db) == 0 and not got)
status["code"] = 503
u.send_pending(now=NEXT + 2 * 3600, path=f, db=db)
st = json.loads(f.read_text())
check("busy twice: the wait doubles", st.get("fails") == 2 and st["retry_at"] - (NEXT + 2 * 3600) >= 1.6 * 3600, st)
check("retry waits: 1, 2, 4, 8, 12, 12 h", [u.retry_wait(n, 0.5) / 3600 for n in range(1, 7)] == [1, 2, 4, 8, 12, 12])
check("retry waits stay within +-20 %", all(0.8 * 3600 <= u.retry_wait(1) <= 1.2 * 3600 for _ in range(100)))
got.clear()
status["code"] = 200
LATER = NEXT + 6 * 3600
check("the finished day is sent", u.send_pending(now=LATER, path=f, db=db) == 1 and len(got) == 1)
check("success clears the wait", "retry_at" not in json.loads(f.read_text()) and "fails" not in json.loads(f.read_text()))
check("sent with the app User-Agent", (got[0]["ua"] or "").startswith("openhop/"), got[0]["ua"])
check("body is the summary", got[0]["body"]["day"] == "2026-11-24" and got[0]["body"]["h"]["hop"][3] == 3)
check("sent only once", u.send_pending(now=LATER, path=f, db=db) == 0 and len(got) == 1)

u.SETTINGS_FILE.write_text(json.dumps({"share_usage": False}), encoding="utf-8")
u.note("hop", mode="warp", now=NEXT, path=f)
check("switch off: nothing is sent", u.send_pending(now=NEXT + 86400, path=f, db=db) == 0 and len(got) == 1)

srv.shutdown()
print(f"{passed}/{passed + failed} passed")
sys.exit(1 if failed else 0)
