"""Proxies with a user and password: list parsing, HTTP CONNECT and SOCKS5 login against local test proxies.

    python tools/test_proxy_auth.py

Nothing leaves this PC: the "destination" is a local echo server and the proxies are tiny local ones.
"""
from __future__ import annotations

import base64
import socket
import sys
import threading
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

from proxy_chain import open_http_proxy_tunnel, parse_proxy_entries, proxy_label  # noqa: E402
from tor_manager import open_socks5_tunnel  # noqa: E402

USER, PWD = "user-abc", "p:ss@w0rd"
passed = failed = 0


def check(name, cond, extra=""):
    global passed, failed
    if cond:
        passed += 1
        print("PASS", name)
    else:
        failed += 1
        print("FAIL", name, extra)


def serve(handler) -> int:
    srv = socket.socket()
    srv.bind(("127.0.0.1", 0))
    srv.listen(8)

    def loop():
        while True:
            c, _ = srv.accept()
            threading.Thread(target=handler, args=(c,), daemon=True).start()
    threading.Thread(target=loop, daemon=True).start()
    return srv.getsockname()[1]


def echo(c):
    with c:
        while True:
            d = c.recv(4096)
            if not d:
                return
            c.sendall(b"echo:" + d)


def pipe(a, b):
    def one(x, y):
        try:
            while True:
                d = x.recv(4096)
                if not d:
                    break
                y.sendall(d)
        except OSError:
            pass
    threading.Thread(target=one, args=(a, b), daemon=True).start()
    one(b, a)


def http_proxy(c):
    buf = b""
    while b"\r\n\r\n" not in buf:
        d = c.recv(4096)
        if not d:
            return
        buf += d
    head = buf.decode("latin-1")
    want = "Proxy-Authorization: Basic " + base64.b64encode(f"{USER}:{PWD}".encode()).decode()
    if want not in head:
        c.sendall(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
        c.close()
        return
    host, port = head.split()[1].rsplit(":", 1)
    up = socket.create_connection((host, int(port)))
    c.sendall(b"HTTP/1.1 200 Connection established\r\n\r\n")
    pipe(c, up)


def socks_proxy(c):
    greet = c.recv(2)
    methods = c.recv(greet[1])
    if 2 not in methods:
        c.sendall(b"\x05\xff")
        c.close()
        return
    c.sendall(b"\x05\x02")
    ver, ulen = c.recv(2)
    u = c.recv(ulen).decode()
    plen = c.recv(1)[0]
    p = c.recv(plen).decode()
    if (u, p) != (USER, PWD):
        c.sendall(b"\x01\x01")
        c.close()
        return
    c.sendall(b"\x01\x00")
    req = c.recv(4)
    if req[3] == 1:
        host = socket.inet_ntoa(c.recv(4))
    else:
        host = c.recv(c.recv(1)[0]).decode()
    port = int.from_bytes(c.recv(2), "big")
    up = socket.create_connection((host, port))
    c.sendall(b"\x05\x00\x00\x01" + socket.inet_aton("127.0.0.1") + b"\x00\x00")
    pipe(c, up)


def talk(s) -> bytes:
    s.sendall(b"hi")
    out = s.recv(100)
    s.close()
    return out


# ---- parsing
E = parse_proxy_entries
cases = {
    "1.2.3.4:8080": ("1.2.3.4", 8080, "", "", ""),
    "1.2.3.4:8080:alice:secret": ("1.2.3.4", 8080, "alice", "secret", ""),
    "gw.dataimpulse.com:823:alice:secret": ("gw.dataimpulse.com", 823, "alice", "secret", ""),
    "alice:secret@1.2.3.4:8080": ("1.2.3.4", 8080, "alice", "secret", ""),
    "alice:secret:1.2.3.4:8080": ("1.2.3.4", 8080, "alice", "secret", ""),
    "socks5://alice:secret@proxy.example:1080": ("proxy.example", 1080, "alice", "secret", "socks5"),
    "http://1.2.3.4:3128/": ("1.2.3.4", 3128, "", "", "http"),
    "[2a09:bac5::1]:1080": ("2a09:bac5::1", 1080, "", "", ""),
    "2a09:bac5::1:1080": ("2a09:bac5::1", 1080, "", "", ""),
    "10808": ("127.0.0.1", 10808, "", "", ""),
    "1.2.3.4:8080:alice:pa:ss": ("1.2.3.4", 8080, "alice", "pa:ss", ""),
}
for raw, want in cases.items():
    e = E(raw)[0]
    got = (e["host"], e["port"], e["user"], e["password"], e["scheme"])
    check(f"parse {raw}", got == want, got)
lst = E("1.1.1.1:80:u:p\r\n2.2.2.2:81:u:p\n# comment\n\n3.3.3.3:82, 4.4.4.4:83; bogus ftp://x:1")
check("parse a list (lines, commas, comments, junk skipped)", [x["host"] for x in lst] == ["1.1.1.1", "2.2.2.2", "3.3.3.3", "4.4.4.4"], lst)
check("empty list falls back to the default", E("")[0]["port"] == 10808)
check("label never shows the password", proxy_label(E("1.2.3.4:8080:alice:secret")[0]) == "1.2.3.4:8080")

# ---- tunnels
dest = serve(echo)
hp = serve(http_proxy)
sp = serve(socks_proxy)
check("HTTP proxy with user+password", talk(open_http_proxy_tunnel("127.0.0.1", dest, "127.0.0.1", hp, username=USER, password=PWD)) == b"echo:hi")
try:
    open_http_proxy_tunnel("127.0.0.1", dest, "127.0.0.1", hp, username=USER, password="wrong")
    check("HTTP proxy wrong password is refused", False)
except ConnectionError as exc:
    check("HTTP proxy wrong password is refused", "407" in str(exc), exc)
check("SOCKS5 proxy with user+password", talk(open_socks5_tunnel("127.0.0.1", dest, "127.0.0.1", sp, username=USER, password=PWD)) == b"echo:hi")
try:
    open_socks5_tunnel("127.0.0.1", dest, "127.0.0.1", sp, username=USER, password="wrong")
    check("SOCKS5 wrong password is refused", False)
except ConnectionError as exc:
    check("SOCKS5 wrong password is refused", "refused" in str(exc), exc)
try:
    open_socks5_tunnel("127.0.0.1", dest, "127.0.0.1", sp, timeout=3)
    check("SOCKS5 without login against a login proxy fails", False)
except ConnectionError:
    check("SOCKS5 without login against a login proxy fails", True)

print(f"{passed}/{passed + failed} passed")
sys.exit(1 if failed else 0)
