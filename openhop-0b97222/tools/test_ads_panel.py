"""Checks src/ads_panel.py («Advertise here» signs in to the advertiser panel). No network: a closed local port.
Run: python tools/test_ads_panel.py   (the full flow against `wrangler dev` is in handoff 36)."""
import os
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "src"))
import ads_panel  # noqa: E402

res = []


def check(name, ok, detail=""):
    res.append(bool(ok))
    print(("ok   " if ok else "FAIL ") + name + (f"  ({detail})" if detail and not ok else ""))


tmp = Path(tempfile.mkdtemp())
key_file = tmp / "ads_key.txt"
ads_panel.LOG = tmp / "notices.log"   # keep the real log folder clean
k1 = ads_panel.app_key(key_file)
k2 = ads_panel.app_key(key_file)
check("key made once and kept", k1 == k2 and len(k1) >= 32 and key_file.exists())
check("key is only letters, digits, - and _", all(c.isalnum() or c in "-_" for c in k1))
key_file.write_text("bad key!", encoding="utf-8")
check("a broken key file is replaced", ads_panel.app_key(key_file) != "bad key!")

os.environ["OPENHOP_ADS_BASE"] = "http://127.0.0.1:9"   # nothing listens there
check("no server: the button opens the ads page (es)", ads_panel.panel_url(True, timeout=2, key_path=key_file) == "https://ads.openhop.cfd/es")
check("no server: the button opens the ads page (en)", ads_panel.panel_url(False, timeout=2, key_path=key_file) == "https://ads.openhop.cfd/")
os.environ["OPENHOP_ADS_BASE"] = "https://evil.example.com"
check("only localhost may replace the real address", ads_panel._base() == "https://ads.openhop.cfd")

print(f"{sum(res)}/{len(res)} passed")
sys.exit(0 if all(res) else 1)
