"""Offline: OpenCode hosts never go out on a direct socket when WARP is down. Fake LOCALAPPDATA, mocked network."""
import os
import socket
import sys
from pathlib import Path

SRC = Path(r"C:\Users\bernat\Documents\42 - openhop\openhop\src")
fake = Path(sys.argv[1]) / "fake_localappdata_noleak"
fake.mkdir(parents=True, exist_ok=True)
os.environ["LOCALAPPDATA"] = str(fake)
os.environ.pop("OUC_STRICT_PROXY", None)
sys.path.insert(0, str(SRC))
import ouc_common  # noqa: E402
import tor_manager  # noqa: E402
import zen_proxy as zp  # noqa: E402

res = []


def check(name, ok, detail=""):
    res.append(bool(ok))
    print(("PASS " if ok else "FAIL ") + name + (f"  [{detail}]" if detail else ""))


direct = []


class FakeSock:
    def settimeout(self, t): pass
    def connect(self, addr): direct.append(addr)
    def close(self): pass
    def bind(self, a): raise OSError("bind failed")


def fake_create(addr, timeout=None):
    direct.append(addr)
    return FakeSock()


def boom(*a, **k):
    raise ConnectionRefusedError("refused")


socket.create_connection = fake_create
zp.socket.create_connection = fake_create
zp.socket.socket = lambda *a, **k: FakeSock()
tor_manager.open_socks5_tunnel = boom
tor_manager.get_active_tor_target = lambda: None
ouc_common.warp_path_leaking = lambda *a, **k: False


class WS:
    def __init__(self, v6): self.v6 = v6
    def get(self, wait_if_rotating=False): return (self.v6, "2606:4700::1")


for scope in ("full", "isolated"):
    ouc_common.current_warp_scope = lambda s=scope: s
    direct.clear()
    try:
        zp._open_warp_direct("opencode.ai", 443, WS(""))
        check(f"{scope}: WARP down -> OpenCode refused", False, f"went direct {direct}")
    except zp.NoRealIpError:
        check(f"{scope}: WARP down -> OpenCode refused, nothing direct", not direct, str(direct))
    except Exception as e:
        check(f"{scope}: WARP down -> OpenCode refused", False, repr(e))

ouc_common.current_warp_scope = lambda: "full"
direct.clear()
try:
    zp._open_warp_direct("opencode.ai", 443, WS("2a09::5"))
    check("full: WARP adapter up -> plain socket allowed (goes through the TUN)", bool(direct))
except Exception as e:
    check("full: WARP adapter up -> plain socket allowed", False, repr(e))

# App-only, but WARP refused proxy mode and runs as a full tunnel (report 20261124-1832): its port 40000 is
# closed and its adapter is up. OpenCode must go out bound to the WARP adapter, not fail with a 503.
pinned = []
real_pinned = zp._open_pinned_v6
zp._open_pinned_v6 = lambda edge, port, v6: (pinned.append((edge, port, v6)), FakeSock())[1]
ouc_common.current_warp_scope = lambda: "isolated"
direct.clear()
try:
    zp._open_warp_direct("opencode.ai", 443, WS("2a09::5"))
    check("isolated, proxy refused, WARP tunnel up -> OpenCode through the WARP adapter",
          pinned and pinned[0][2] == "2a09::5" and not direct, f"{pinned} {direct}")
except Exception as e:
    check("isolated, proxy refused, WARP tunnel up -> OpenCode through the WARP adapter", False, repr(e))
zp._open_pinned_v6 = real_pinned
ouc_common.current_warp_scope = lambda: "full"

direct.clear()
try:
    zp._open_warp_direct("models.dev", 443, WS(""))
    check("other host, not strict: still works (unchanged)", bool(direct))
except Exception as e:
    check("other host, not strict: still works", False, repr(e))

# Handler: a non-NoRealIp failure for OpenCode must not be retried direct.
sent = []
H = zp._make_handler(WS(""))
zp._open_upstream = lambda h, p, w: (_ for _ in ()).throw(TimeoutError("slow"))
h = H.__new__(H)
import io  # noqa: E402
h.rfile = io.BytesIO(b"CONNECT opencode.ai:443 HTTP/1.1\r\nHost: opencode.ai\r\n\r\n")
h.wfile = io.BytesIO()
h.connection = None
h._send_err = lambda code, reason: sent.append((code, reason))
direct.clear()
h.handle()
check("handler: OpenCode CONNECT failure -> 503, no direct retry",
      sent and sent[0][0] == 503 and sent[0][1] == zp.NO_REAL_IP_REASON and not direct, f"{sent} {direct}")

sent.clear(); direct.clear()
h.rfile = io.BytesIO(b"CONNECT example.com:443 HTTP/1.1\r\n\r\n")
zp._relay = lambda *a, **k: None
h.handle()
check("handler: other host still falls back direct (unchanged)", direct and not sent, f"{sent} {direct}")

print(f"{sum(res)}/{len(res)} passed")
sys.exit(0 if all(res) else 1)
