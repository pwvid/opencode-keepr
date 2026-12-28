"""Offline: zen_guard._move_limited_chats decisions with chat_handoff mocked. Fake LOCALAPPDATA."""
import os
import sys
import types
from pathlib import Path

SRC = Path(r"C:\Users\bernat\Documents\42 - openhop\openhop\src")
fake = Path(sys.argv[1]) / "fake_localappdata_chatmove"
(fake / "openhop" / "guard").mkdir(parents=True, exist_ok=True)
(fake / "openhop" / "app_settings.json").unlink(missing_ok=True)
os.environ["LOCALAPPDATA"] = str(fake)
sys.path.insert(0, str(SRC))
os.environ["OPENHOP_NEWCHAT"] = "1"   # off in 3.8 (chat_handoff.AVAILABLE); test the feature itself
import zen_guard as g  # noqa: E402

assert str(g.GUARD_LOG_FILE).startswith(str(fake))
res = []


def check(name, ok, detail=""):
    res.append(bool(ok))
    print(("PASS " if ok else "FAIL ") + name + (f"  [{detail}]" if detail else ""))


moves, mapping = [], {}
ch = types.ModuleType("chat_handoff")
ch.AVAILABLE = True
ch.root_chat = lambda sid: {"child1": "parentA"}.get(sid, sid)
ch.already_moved = lambda sid: next((n for n, v in mapping.items() if v["from"] == sid), "")
ch.moved_from = lambda sid: mapping.get(sid)
ANSWERS = {}
ch.answers = lambda sid: ANSWERS.get(sid, 5)


def move(sid):
    if sid == "broken":
        return "", "couldn't read that chat"
    new = "new_" + sid
    mapping[new] = {"from": sid, "at": NOW}
    moves.append(sid)
    return new, "ok"


ch.move_to_new_chat = move
sys.modules["chat_handoff"] = ch
NOW = 1_000_000
g._save_state = lambda st: None

ch.AVAILABLE = False
left, handled = g._move_limited_chats({}, ["chatX"], NOW)
check("3.8: switched off in code -> nothing moved, needs a new IP", moves == [] and left == ["chatX"] and handled == 0)
ch.AVAILABLE = True

st = {"pending": {"chatX": NOW, "child1": NOW}}
left, handled = g._move_limited_chats(st, ["chatX", "chatX", "child1"], NOW)
check("two chats moved, duplicates once, sub-agent -> its parent", moves == ["chatX", "parentA"] and handled == 2
      and left == [], f"{moves} {handled} {left}")
check("moved chats leave 'pending'", st["pending"] == {}, str(st["pending"]))

left, handled = g._move_limited_chats(st, ["chatX"], NOW + 5)
check("already moved: not moved again, no new IP", moves == ["chatX", "parentA"] and handled == 1 and left == [])

left, handled = g._move_limited_chats(st, ["new_chatX"], NOW + 30)
check("a chat openhop just opened hits the limit -> needs a new IP", left == ["new_chatX"] and handled == 0,
      f"{left} {handled}")

left, handled = g._move_limited_chats(st, ["new_chatX"], NOW + 600)
check("...but after a while (its own limit) it moves again", left == [] and moves[-1] == "new_chatX")

mapping["new_chatY"] = {"from": "chatY", "at": NOW}
ANSWERS["new_chatY"] = 0
moves_before = list(moves)
left, handled = g._move_limited_chats({}, ["new_chatY"], NOW + 5000)
check("a chat openhop opened with no answer yet -> new IP, no new chat", left == ["new_chatY"] and moves == moves_before,
      f"{left} {moves}")
ANSWERS["new_chatY"] = 3
left, handled = g._move_limited_chats({}, ["new_chatY"], NOW + 5000)
check("...once it has answers, its own limit -> moved again", left == [] and moves[-1] == "new_chatY", f"{left} {moves}")

ANSWERS["userNew"] = 0
left, handled = g._move_limited_chats({}, ["userNew"], NOW + 650)
check("any chat with no answer yet (e.g. a brand-new chat) -> new IP, no new chat", left == ["userNew"] and "userNew" not in moves)

left, handled = g._move_limited_chats(st, ["broken"], NOW + 700)
check("can't read the chat -> falls back to a new IP", left == ["broken"])

st["chat_moves_at"] = [NOW + 700] * g.CHAT_MOVES_PER_HOUR
left, handled = g._move_limited_chats(st, ["chatZ"], NOW + 800)
check("hourly cap -> new IP instead", left == ["chatZ"] and "chatZ" not in moves)

(fake / "openhop" / "app_settings.json").write_text('{"new_chat_on_limit": false}', encoding="utf-8")
left, handled = g._move_limited_chats({}, ["chatQ"], NOW + 5000)
check("switch off -> old behaviour", left == ["chatQ"] and handled == 0)

print(f"{sum(res)}/{len(res)} passed")
sys.exit(0 if all(res) else 1)
