"""«Advertise here» from the app: opens the advertiser panel already signed in, with no email.

The app keeps a random secret (ads_key.txt in the data folder, made the first time). It sends it to
ads.openhop.cfd/api/ads/login/app, which finds or makes that PC's advertiser account and answers with a one-time
link (valid 2 minutes) that the browser opens. Paying needs an email; once one is added, the key stops signing in
and the panel asks for the email instead (the server decides that, see web/src/ads-store.mjs appLogin).
If anything fails, the button still opens the ads page (the landing) so it never does nothing.
"""
from __future__ import annotations

import json
import os
import secrets
import urllib.error
import urllib.request
from pathlib import Path

from ouc_common import DEST_DIR, VERSION, append_log

ADS_BASE = "https://ads.openhop.cfd"
KEY_FILE = DEST_DIR / "ads_key.txt"
LOG = DEST_DIR / "logs" / "notices.log"


def _base() -> str:
    # For local testing only: OPENHOP_ADS_BASE=http://127.0.0.1:8798 (never anything else but localhost).
    url = os.environ.get("OPENHOP_ADS_BASE", "").rstrip("/")
    if url.startswith("http://127.0.0.1:") or url.startswith("http://localhost:"):
        return url
    return ADS_BASE


def landing(es: bool) -> str:
    return ADS_BASE + ("/es" if es else "/")


def app_key(path: Path | None = None) -> str:
    """This PC's secret for the ads panel (43 letters/digits/-/_), made once."""
    path = path or KEY_FILE
    try:
        k = path.read_text(encoding="utf-8").strip()
        if 32 <= len(k) <= 128 and all(c.isalnum() or c in "-_" for c in k):
            return k
    except OSError:
        pass
    k = secrets.token_urlsafe(32)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    tmp.write_text(k, encoding="utf-8")
    os.replace(tmp, path)
    return k


def panel_url(es: bool, timeout: float = 10.0, key_path: Path | None = None) -> str:
    """The one-time link into the panel, or the ads page if the server can't be reached."""
    base = _base()
    try:
        body = json.dumps({"key": app_key(key_path), "lang": "es" if es else "en"}).encode("utf-8")
        req = urllib.request.Request(base + "/api/ads/login/app", data=body, method="POST",
                                     headers={"User-Agent": f"openhop/{VERSION}", "Content-Type": "application/json",
                                              "Accept": "application/json"})
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            data = json.loads(resp.read(4096).decode("utf-8") or "{}")
        url = str(data.get("url") or "")
        # Only ever the panel on our own site.
        if data.get("ok") and url.startswith(base + "/panel") and len(url) < 300 and not any(c in url for c in " \"'<>\\`"):
            return url
        append_log(LOG, f"ads panel login refused: {data.get('code') or 'bad answer'}")
    except urllib.error.HTTPError as exc:
        append_log(LOG, f"ads panel login failed: HTTP {exc.code}")
    except Exception as exc:
        append_log(LOG, f"ads panel login failed: {exc}")
    return landing(es)
