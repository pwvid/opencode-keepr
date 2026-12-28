"""The report's leak check: "IP LEAK" only when OpenCode itself leaves with the PC's own address.
No network: every route is faked.

    python tools\\test_report_leak.py
"""
from __future__ import annotations

import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

TMP = Path(tempfile.mkdtemp(prefix="openhop-report-leak-"))
os.environ["LOCALAPPDATA"] = str(TMP)
os.environ["USERPROFILE"] = str(TMP)
sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "src"))

import report_bundle as rb  # noqa: E402

OWN = {"ok": True, "ip": "198.51.100.7", "warp": "off"}
WARP = {"ok": True, "ip": "2a09:bac1:1::1", "warp": "on"}
DOWN = {"ok": False, "error": "x"}


class Leak(unittest.TestCase):
    def check(self, proxy, opencode, connect=True, socks=WARP):
        def http(route, url=""):
            if url == rb.OPENCODE_TRACE_URL:
                self.asked = True
                return dict(opencode)
            return dict(proxy if route else OWN)

        self.asked = False
        with patch.object(rb, "_trace_http", http), patch.object(rb, "_trace_socks5", lambda _p: dict(socks)), \
                patch.object(rb, "_proxy_connect_ok", lambda *_a, **_k: connect):
            return rb.egress_check()

    def test_protected_route(self):
        out = self.check(WARP, WARP)
        self.assertIs(out["real_ip_leak"], False)
        self.assertFalse(self.asked, "no extra request when there's nothing to doubt")

    def test_slow_warp_other_sites_direct_opencode_protected(self):
        out = self.check(OWN, WARP)
        self.assertIs(out["real_ip_leak"], False)
        self.assertIs(out["other_sites_go_direct"], True)
        self.assertIs(out["opencode_held_back"], False)
        self.assertEqual(out["routes"]["opencode_ai"]["warp"], "on")

    def test_opencode_blocked(self):
        out = self.check(OWN, DOWN, connect=False, socks=DOWN)
        self.assertIs(out["real_ip_leak"], False)
        self.assertIs(out["opencode_held_back"], True)

    def test_a_real_leak_is_still_a_leak(self):
        self.assertIs(self.check(OWN, OWN)["real_ip_leak"], True)

    def test_let_out_but_unreadable_is_unknown(self):
        self.assertIsNone(self.check(OWN, DOWN, connect=True)["real_ip_leak"])


if __name__ == "__main__":
    unittest.main(verbosity=1)
