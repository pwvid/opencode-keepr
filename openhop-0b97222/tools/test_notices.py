"""Offline: the notices check waits 15 min, longer only when the server asks (low-spend mode), backs off on failures.

Run: python tools\\test_notices.py <scratch dir>   (fake LOCALAPPDATA, no network)
"""
import io
import json
import os
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch
from urllib.error import HTTPError

SRC = Path(__file__).resolve().parent.parent / "src"
os.environ["LOCALAPPDATA"] = str(Path(sys.argv[1] if len(sys.argv) > 1 else tempfile.mkdtemp()) / "fake_lad_notices")
sys.path.insert(0, str(SRC))
os.environ["OPENHOP_TURBO"] = "0"   # the plain checks below; the Turbo list part is tested on its own
import notices  # noqa: E402

res = []


def check(name, ok, detail=""):
    res.append(bool(ok))
    print(("PASS " if ok else "FAIL ") + name + (f"  [{detail}]" if detail else ""))


M = 60
S = notices.sanitize
check("normal = 15 min", notices.REFRESH_EVERY == 15 * M)
check("no field -> 15 min", S({})["next_check_s"] == 15 * M)
check("server asks 60 min -> 60", S({"next_check_s": 3600})["next_check_s"] == 60 * M)
check("server asks 30 min -> 30", S({"next_check_s": 1800})["next_check_s"] == 30 * M)
check("server asks 1 min -> still 15 (can't shorten)", S({"next_check_s": 60})["next_check_s"] == 15 * M)
check("0 -> 15", S({"next_check_s": 0})["next_check_s"] == 15 * M)
check("junk -> 15", S({"next_check_s": "x"})["next_check_s"] == 15 * M and S({"next_check_s": -5})["next_check_s"] == 15 * M)
check("server asks 2 h -> 120 (4.1.4)", S({"next_check_s": 7200})["next_check_s"] == 120 * M)
check("huge -> 120 max", S({"next_check_s": 10 ** 8})["next_check_s"] == 120 * M)
check("not a dict -> 15", S(None)["next_check_s"] == 15 * M)

W = notices.next_wait
mid = 0.5  # rand=0.5 -> no jitter
check("ok, normal -> 15 min", W(True, 0, 900, mid) == 15 * M)
check("ok, low-spend -> 60 min", W(True, 0, 3600, mid) == 60 * M)
check("ok, bad hint -> 15", W(True, 0, 5, mid) == 15 * M and W(True, 0, 0, mid) == 15 * M)
check("fail 1 -> 15", W(False, 1, 3600, mid) == 15 * M)
check("fail 2 -> 30", W(False, 2, 900, mid) == 30 * M)
check("fail 3 -> 60", W(False, 3, 900, mid) == 60 * M)
check("fail 4 -> 120", W(False, 4, 900, mid) == 120 * M)
check("fail 9 -> still 120", W(False, 9, 900, mid) == 120 * M)
check("jitter low end -10 %", abs(W(True, 0, 900, 0.0) - 15 * M * 0.9) < 1e-6)
check("jitter high end +10 %", abs(W(True, 0, 900, 1.0) - 15 * M * 1.1) < 1e-6)
rs = [W(True, 0, 900) for _ in range(200)]
check("random waits stay within +-10 %", all(15 * M * 0.9 <= r <= 15 * M * 1.1 for r in rs) and len(set(rs)) > 50)
check("a stale copy is trusted well past the longest wait", notices.TRUST_CACHE_FOR >= 3 * notices.MAX_WAIT)

# ---------------------------------------------------------------- live endpoint and fallback
class Reply(io.BytesIO):
    status = 200

    def __init__(self, url, payload):
        super().__init__(json.dumps(payload).encode("utf-8"))
        self.url = url

    def geturl(self):
        return self.url


live, legacy = notices.NOTICES_URL, notices.LEGACY_NOTICES_URL
live_data = {"v": 1, "updated": 100, "maintenance": {"mode": "off"}, "notices": []}
old_data = {**live_data, "updated": 50, "maintenance": {"mode": "block_soft"}}
urls = []


def serve_response(replies):
    def open_url(req, timeout):
        urls.append(req.full_url)
        response = replies[req.full_url]
        if isinstance(response, Exception):
            raise response
        return response
    return patch.object(notices.urllib.request, "urlopen", side_effect=open_url)


with serve_response({live: Reply(live, live_data)}):
    check("successful live check needs no static request", notices.fetch() and urls == [live])
    check("keeps the live response", notices._cached()["updated"] == 100)
    check("live answer -> normal pace (4.1.4)", notices._last_fetch["live"] is True)
for failed_live in (HTTPError(live, 503, "unavailable", {}, None), Reply(live, {}), Reply("https://example.com", live_data)):
    urls.clear()
    with serve_response({live: failed_live, legacy: Reply(legacy, old_data)}):
        check("failed live check falls back to the static file", notices.fetch() and urls == [live, legacy])
        check("static fallback can carry maintenance", notices._cached()["maintenance"]["mode"] == "block_soft")
        check("only the static copy answered -> back off like a failure (4.1.4)", notices._last_fetch["live"] is False)
with serve_response({live: Reply(live, {}), legacy: Reply(legacy, [])}):
    check("two invalid replies leave the last good copy in place", not notices.fetch() and notices._cached()["updated"] == 50)

# 4.0.2: the live answer also brings the Turbo list (one request instead of two); the guard merges it later.
import turbo  # noqa: E402
turbo_list = {"ok": True, "full": True, "next": 1795700100000, "total": 1, "entries": [["abcdef0123456789", "2026-11-26", "w", 1]]}
asked = f"{live}?turbo_since=1234"
urls.clear()
with patch.object(notices, "_turbo_since", return_value=1234), serve_response({asked: Reply(asked, {**live_data, "updated": 120, "turbo": turbo_list})}):
    check("Turbo on: one request asks for the list too", notices.fetch() and urls == [asked], str(urls))
feed = json.loads(turbo.FEED_FILE.read_text(encoding="utf-8"))
check("the list is kept for the guard", feed["body"]["entries"] == turbo_list["entries"])
check("the notices are read as usual", notices._cached()["updated"] == 120 and "turbo" not in notices._cached())
turbo.FEED_FILE.unlink()
urls.clear()
with patch.object(notices, "_turbo_since", return_value=-1), serve_response({live: Reply(live, live_data)}):
    check("Turbo off: no list asked", notices.fetch() and urls == [live])
check("Turbo off: nothing kept", not turbo.FEED_FILE.exists())

# ---------------------------------------------------------------- ads
GO = notices.AD_GO


def ad(i, **kw):
    return {"kind": "ad", "id": i, "title": "Potato Panic", "body": "A fast game.", "link": GO + i, "show": "banner",
            "min_version": "4.0.0", **kw}


d = S({"notices": [ad("n_a1"), ad("n_bad", link="https://evil.example/"), ad("n_bad2", link=GO + "n_other"),
                   ad("n_long", title="x" * 90, body="y\n" * 100, dismissible=False, show="both", style="danger")]})
ids = [n["id"] for n in d["notices"]]
check("ad kept with its own /go/ link", "n_a1" in ids)
check("ad with a link not to openhop.cfd/go/<its id> is dropped", "n_bad" not in ids and "n_bad2" not in ids)
long_ad = next(n for n in d["notices"] if n["id"] == "n_long")
check("ad texts cut to 60/140 and one line",
      len(long_ad["title"]) == 60 and len(long_ad["body"]) <= 140 and "\n" not in long_ad["body"], long_ad["body"][:20])
check("ad always closable, banner unless popup, plain style",
      long_ad["dismissible"] is True and long_ad["show"] == "banner" and long_ad["style"] == "plain")
check("plain notices say kind notice", S({"notices": [{"id": "n_x", "title": "hi"}]})["notices"][0]["kind"] == "notice")

import time  # noqa: E402


def serve(items):
    notices.CACHE_FILE.parent.mkdir(parents=True, exist_ok=True)
    notices.CACHE_FILE.write_text(json.dumps({"fetched": int(time.time()), "data": S({"notices": items})}), encoding="utf-8")


serve([ad("n_p1", show="popup"), ad("n_p2", show="popup"), ad("n_b1"), ad("n_b2"), ad("n_b3"), {"id": "n_note", "title": "hi"}])
cur = [n["id"] for n in notices.current("4.0.0")["notices"]]
check("slots: 3 ads max (1 popup + 2 banners), notices untouched", cur == ["n_p1", "n_b1", "n_b2", "n_note"], str(cur))
check("old version (3.8.1) never sees ads", [n["id"] for n in notices.current("3.8.1")["notices"]] == ["n_note"])
notices.ad_seen("n_p1", "popup")
again = [n["id"] for n in notices.current("4.0.0")["notices"]]
check("seen popup never pushes out a banner ad", again == ["n_b1", "n_b2", "n_note"], str(again))
serve([ad("n_p1", show="popup"), ad("n_b1"), {"id": "n_note", "title": "hi"}])
again = {n["id"]: n["show"] for n in notices.current("4.0.0")["notices"]}
check("ad popup at most once a day: then it stays as a banner if one is free", again.get("n_p1") == "banner", str(again))
notices.ad_seen("n_b1", "banner")
notices.ad_seen("n_b1", "banner")
today = notices.utc_day()
check("seen ids per UTC day, no repeats", notices.ads_seen_on(today) == ["n_p1", "n_b1"], str(notices.ads_seen_on(today)))
notices.ad_seen("n_b1", view_order="o_1234567890")
notices.ad_seen("n_b1", view_order="o_1234567890")
notices.ad_seen("n_p1", view_order="not-an-order")
check("only actual views orders are kept, once per UTC day",
      notices.ad_orders_seen_on(today) == ["o_1234567890"] and notices.ads_seen_on(today) == ["n_p1", "n_b1"])
notices.dismiss("n_b1")
check("a closed ad stays closed", "n_b1" not in [n["id"] for n in notices.current("4.0.0")["notices"]])

# logo / video / pinned
M_ = notices.AD_MEDIA
d = S({"notices": [
    ad("n_l1", logo=M_ + "n_l1/logo.png", pinned=True),
    ad("n_l2", logo="https://evil.example/x.png"),
    ad("n_l3", logo=M_ + "../secret.png"),
    ad("n_l4", logo=M_ + "n_l4/logo.svg"),
    ad("n_v1", show="popup", video={"hd": M_ + "n_v1/hd.mp4", "sd": M_ + "n_v1/sd.webm", "poster": M_ + "n_v1/p.webp"}),
    ad("n_v2", show="banner", video={"hd": M_ + "n_v2/hd.mp4"}),
    ad("n_v3", show="popup", video={"hd": "https://cdn.example/hd.mp4"}),
]})
by = {n["id"]: n for n in d["notices"]}
check("logo from openhop.cfd/ad-media kept", by["n_l1"]["logo"] == M_ + "n_l1/logo.png")
check("logo from elsewhere, with .. or svg is dropped",
      by["n_l2"]["logo"] == "" and by["n_l3"]["logo"] == "" and by["n_l4"]["logo"] == "")
check("pinned only when true", by["n_l1"]["pinned"] is True and by["n_l2"]["pinned"] is False)
check("video kept on popups", by["n_v1"].get("video", {}).get("sd") == M_ + "n_v1/sd.webm")
check("no video on banners or from other hosts", "video" not in by["n_v2"] and "video" not in by["n_v3"])

serve([ad("n_pin", pinned=True), ad("n_free")])
notices.dismiss("n_pin")
notices.dismiss("n_free")
ids_now = [n["id"] for n in notices.current("4.0.0")["notices"]]
check("closing a pinned ad hides it for today only", "n_pin" not in ids_now and "n_free" not in ids_now, str(ids_now))
tomorrow = time.time() + 86400
st = json.loads(notices.STATE_FILE.read_text(encoding="utf-8"))
check("pinned ad not closed for good", "n_pin" not in st.get("dismissed", []) and st.get("snoozed", {}).get("n_pin") == today)
_real_time = notices.time.time
notices.time.time = lambda: tomorrow
try:
    serve([ad("n_pin", pinned=True), ad("n_free")])   # a fresh copy "tomorrow"
    back = [n["id"] for n in notices.current("4.0.0")["notices"]]
finally:
    notices.time.time = _real_time
check("next day the pinned ad is back, the other stays closed", back == ["n_pin"], str(back))

import usage_stats  # noqa: E402
payload = usage_stats._ads_of_day(today)
check("usage summary carries the day's ads, views orders and app language",
      payload.get("ads") == ["n_p1", "n_b1"] and payload.get("ad_orders") == ["o_1234567890"]
      and payload.get("lang") in ("en", "es") and usage_stats._ads_of_day("2001-01-01") == {})


serve([ad("n_onlyes", lang="es"), ad("n_onlyen", lang="en"), ad("n_both")])
_sp = notices.spanish
try:
    notices.spanish = lambda: True
    es_ids = [n["id"] for n in notices.current("4.0.0")["notices"]]
    notices.spanish = lambda: False
    en_ids = [n["id"] for n in notices.current("4.0.0")["notices"]]
finally:
    notices.spanish = _sp
check("an ad for one language only goes to apps in that language", es_ids == ["n_onlyes", "n_both"] and en_ids == ["n_onlyen", "n_both"], f"{es_ids} {en_ids}")

serve([ad("n_lnk")])
try:
    notices.spanish = lambda: True
    lnk_es = [n.get("link") for n in notices.current("4.0.0")["notices"]]
    notices.spanish = lambda: False
    lnk_en = [n.get("link") for n in notices.current("4.0.0")["notices"]]
finally:
    notices.spanish = _sp
check("the ad's /go/ link says the app's language", lnk_es == [GO + "n_lnk?l=es"] and lnk_en == [GO + "n_lnk?l=en"], f"{lnk_es} {lnk_en}")

print(f"{sum(res)}/{len(res)} passed")
sys.exit(0 if all(res) else 1)
