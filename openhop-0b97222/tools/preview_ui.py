"""Render src/ui/index.html headlessly with a mocked pywebview API and save a PNG screenshot.

No window is shown and the real desktop/mouse is never touched.

Usage:
    python tools/preview_ui.py                      # healthy state, 1180x790
    python tools/preview_ui.py --state bad          # broken state (health issues listed)
    python tools/preview_ui.py --tab opencode --size 1180x1000 --out shot.png
    python tools/preview_ui.py --view simple        # Simple view (default unless --tab is given)
    python tools/preview_ui.py --page notify --notice hop            # notification popup
    python tools/preview_ui.py --page tray --state bad                # tray menu
    python tools/preview_ui.py --mode tor           # connection type tor | custom | clean | warp
    python tools/preview_ui.py --eval "document.getElementById('btnUninstall').click()"
    python tools/preview_ui.py --modal report-files   # Report-a-problem dialog (report | report-files | report-sent | report-error)
    python tools/preview_ui.py --lang es            # Spanish (works with every page: index, notify, tray)

Any JavaScript error (or console.error) is drawn as a red box in the top-left corner of the
screenshot, so a clean screenshot means the page ran without errors.

Open the PNG afterwards to review it.
"""

from __future__ import annotations

import argparse
import json
import base64
import pathlib
import re
import subprocess
import sys
import tempfile
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
EDGE_CANDIDATES = (
    r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
    r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
)

# Injected into every preview: one frame should show the final state, not a colour change halfway through.
NO_MOTION = "<style>*,*::before,*::after{transition:none!important;animation:none!important}</style>"


VPN_STATE = "on"


TURBO_MOCK = {"enabled": True, "state": "on", "listed": 1243, "skipped_today": 3, "reported_today": 1,
              "skipped_total": 41, "reported_total": 9, "synced": 0, "last_ok": 0}
TURBO_STATES = {
    "on": {"skipped_today": 0, "reported_today": 0, "skipped_total": 0, "reported_total": 0},
    "skipped": {},
    "paused": {"state": "paused", "listed": 0},
    "starting": {"state": "starting", "listed": 0, "skipped_today": 0, "reported_today": 0,
                 "skipped_total": 0, "reported_total": 0, "synced": 0},
    "off": {"enabled": False, "state": "off"},
}

def mock_vpns() -> str:
    """detect_vpns() as the app would answer it: the real VPN apps and icons of this PC (read-only)."""
    sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent / "src"))
    try:
        from vpn_detect import catalog_names, detect, tunnel_adapters
        vpns = detect(with_icons=True)
        adapters = [{"name": a["name"], "desc": a["desc"], "connected": bool(a["up"] and (a["v4"] or a["v6"]))}
                    for a in tunnel_adapters()]
        known = catalog_names()
    except Exception:
        vpns, adapters, known = [], [], []
    if VPN_STATE.startswith("wg"):
        # WireGuard files in use: three made-up Proton free servers (no real files are read).
        confs = [{"name": f"wg-{c}.conf", "label": c, "endpoint": f"203.0.113.{i}:51820",
                  "exit_ip": f"203.0.113.{i}" if i < 3 else "", "exit_at": 0}
                 for i, c in enumerate(["NL-FREE-12", "JP-FREE-3", "US-FREE-41"], start=1)]
        vpns = [v for v in vpns if v.get("kind") != "wireguard"] + [{
            "id": "wireguard", "name": "WireGuard", "plan": "free", "kind": "wireguard", "auto": True,
            "installed": True, "connected": True, "confs": confs, "current": "wg-JP-FREE-3.conf", "ready": True,
            "icon": "", "exe": "", "adapter": "", "ip": "", "manual": False, "version": ""}]
    return json.dumps({"ok": True, "vpns": vpns, "known": known, "adapters": adapters, "message": "mock"})


def mock_state(kind: str, mode: str) -> dict:
    now = int(time.time())
    health = {
        "ok": {"status": "ok", "title": "Everything is working",
               "sub": "Connected through WARP. It changes IP only at the limit.", "issues": []},
        "off": {"status": "off", "title": "openhop is off",
                "sub": "OpenCode uses your normal connection, with your own IP.", "issues": []},
        "pause": {"status": "off", "title": "openhop is paused",
                  "sub": "It turns back on by itself at 23:10. OpenCode uses your normal connection meanwhile.",
                  "issues": []},
        "warn": {"status": "warn", "title": "Working, with warnings",
                 "sub": "OpenCode works, but something below should be turned on.", "issues": [
                     {"level": "warn", "title": "Auto-rotation is off",
                      "detail": "It isn't running, so when you hit the free limit you'll have to get a new IP by hand.",
                      "fix": "start_guard", "fix_label": "Turn on"}]},
        "bad": {"status": "bad", "title": "OpenCode needs attention",
                "sub": "Fix the problem below and OpenCode will work again.", "issues": [
                    {"level": "bad", "title": "OpenCode can't connect right now",
                     "detail": "openhop's background service is stopped, so OpenCode's messages fail.",
                     "fix": "start_keeper", "fix_label": "Start it"},
                    {"level": "warn", "title": "Auto-rotation is off",
                     "detail": "It isn't running, so when you hit the free limit you'll have to get a new IP by hand.",
                     "fix": "start_guard", "fix_label": "Turn on"}]},
        "busy": {"status": "busy", "title": "Rotating to a fresh IP…",
                 "sub": "This takes about 10–15 seconds. OpenCode will continue automatically.", "issues": []},
        "fixing": {"status": "busy", "title": "Looking for a free IP",
                   "sub": "Your chat carries on once openhop finds one.", "issues": [],
                   "incident": {"phase": "fixing", "id": 1, "since": now - 83, "tried": 3, "attempt": 4, "max": 6,
                                "next": "tor", "back_at": now + 9000}},
        "paused": {"status": "warn", "title": "Waiting for a free address",
                   "sub": "OpenCode's free messages ran out on every address openhop tried. Your chat is paused, "
                          "not lost: it continues by itself once an address works.", "issues": [
                       {"level": "warn", "title": "Every address tried was already used up",
                        "detail": "Today's free messages on WARP are used up. It retries at 14:05, or try Tor now.", "fix": "use_tor", "fix_label": "Try Tor"}],
                   "incident": {"phase": "paused", "id": 1, "since": now - 260, "tried": 15, "attempt": 15,
                                "max": 15, "retry_at": now + 150, "back_at": now + 9000}},
        "search_off": {"status": "warn", "title": "Search stopped",
                       "sub": "openhop tells you when free messages are back, around 01:13.", "issues": [],
                       "incident": {"phase": "paused", "id": 1, "since": now - 260, "tried": 4, "max": 6,
                                    "stopped": now + 9000, "retry_at": now + 9000, "back_at": now + 9000}},
        "autotor": {"status": "ok", "title": "Everything is working",
                    "sub": "WARP's addresses were used up, so openhop switched to Tor by itself. It goes back to WARP "
                           "after 02:05. OpenCode is connected through the Tor network.", "issues": []},
        "stuck": {"status": "warn", "title": "2 chats are stopped at the free limit",
                  "sub": "They hit the free limit and nothing fixed it. Press New IP and openhop continues them.",
                  "issues": [{"level": "warn", "title": "Stopped chats need a new IP",
                              "detail": "openhop gets a new IP and sends 'continue' to them.",
                              "fix": "rescue_stuck", "fix_label": "New IP"}]},
    }[kind]
    ok = kind in ("ok", "busy", "fixing", "paused", "search_off", "stuck", "autotor")
    off = kind in ("off", "pause")
    long_line = ("11-15 12:04:31 hop: WARP registration deleted, new device key registered, reconnecting TUN; "
                 "egress 2a09:bac5:499:a82::1f:3c -> 2a09:bac5:31f:12c::4a:9 (edge 2606:4700:30::ac43:a082, took 11.8s)")
    return {
        "off": off,
        "off_until": now + 1800 if kind == "pause" else 0,
        "health": health,
        "recent_errors": [
            {"code": "rate_limited", "title": "Free usage limit reached",
             "detail": "OpenCode's free limit was hit for this IP. openhop gets a fresh IP by itself; press Fix to get one right now.",
             "fix": "hop", "ts": now - 420, "count": 3, "where": "chat"},
            {"code": "conn_dropped", "title": "Connection dropped mid-reply",
             "detail": "The connection closed while the model was answering (often during an IP rotation). Just send 'continue' to resume.",
             "fix": None, "ts": now - 3900, "count": 1, "where": "chat"},
            {"code": "proxy_down", "title": "OpenCode couldn't reach the local proxy",
             "detail": "Nothing was listening on 127.0.0.1:41987, usually because the background service was stopped or restarting.",
             "fix": "start_keeper", "ts": now - 86400 * 2, "count": 12, "where": "background"}],
        "warp": {"mode": "WarpProxy", "rotating": kind == "busy", "connected": kind != "bad", "is_cf": True, "adapter_v6": "",
                 "egress_v6": "2a09:bac5:499:a82::1f:3c", "egress_prefix": "2a09:bac5:499:a82", "checking_egress": False},
        "services": {"is_admin": False, "keeper_running": not off, "guard_running": ok, "proxy_listening": ok,
                     "firewall_installed": False, "keeper_task": True, "guard_task": True, "auto_resume": True,
                     "turbo": TURBO_MOCK,
                     "night": {"available": True, "on": kind == "fixing", "shutdown": True, "chats": 2}},
        "lane": {"desktop_kind": "native", "pinned_edge": "2606:4700:30::ac43:a082", "edge_override": "auto",
                 "edge_pool": ["2606:4700:30::ac43:a082", "2606:4700:30::6812:2c5b"],
                 "desktop_service_wired": not off, "strict_mode": False, "path_wired": True},
        "stats": {"hops": 2, "db": {"projects": 5, "sessions": 46}, "blacklist_count": 3, "last_hop": now - 3600,
                  "blacklist": ["2a09:bac5:499:a82", "2a09:bac1:76a0:5b8", "2a09:bac5:31f:12c"],
                  # back_at = the next 01:05 UTC (what the guard's next_free_reset() gives)
                  "used_ips": {"tried_today": 14, "used_up": 11, "back_at": (now // 86400 + 1) * 86400 + 3900}},
        "logs": {"guard": ["11-15 12:00:58 guard up (poll 10s, cooldown 75s, warp=found)",
                           "11-15 12:03:12 wall detected in opencode.log (FreeUsageLimitError) -> rotating", long_line,
                           "11-15 12:04:43 auto-resume: sent 'continue' to session ses_8f2a1c"],
                 "keeper": ["11-15 12:00:58 keeper up (tick=45s, warp=found)",
                            "11-15 12:00:59 proxy listening on 127.0.0.1:41987 (exclusive)"], "opencode": []},
        "egress": {"mode": mode, "warp_scope": "isolated",
                   "auto_tor_until": (now // 86400 + 1) * 86400 + 3900 if kind == "autotor" and mode == "tor" else 0, "tor_active": mode == "tor", "tor_running": mode == "tor",
                   "tor_target": "127.0.0.1:9050" if mode == "tor" else "Not running",
                   "custom_proxy": "185.12.40.7:8000:user1:pass1\n185.12.40.8:8000:user1:pass1\n185.12.40.9:8000:user1:pass1", "custom_type": "http", "custom_valid": True, "custom_pool_count": 3, "custom_node": "185.12.40.7:8000",
                   "custom_current_node": "185.12.40.7:8000 (#1/3)",
                   "clean_endpoints": ["162.159.192.1:2408", "162.159.193.5:2408", "188.114.97.3:500"],
                   "vpn_id": ("wireguard" if VPN_STATE.startswith("wg") else "norton") if mode == "vpn" else "",
                   "vpn_name": ("WireGuard" if VPN_STATE.startswith("wg") else "Norton VPN") if mode == "vpn" else "",
                   "vpn_connected": mode == "vpn" and VPN_STATE != "off",
                   "vpn_ip": ("JP-FREE-3" if VPN_STATE.startswith("wg") else "100.120.72.174") if mode == "vpn" and VPN_STATE != "off" else "",
                   "vpn_auto": VPN_STATE.startswith("wg"),
                   "vpn_wait": ({"since": now - 40, "old_ip": "51.48.146.152", "vpn": "norton"} if VPN_STATE == "wait"
                                else {"since": now - 5, "old_ip": "203.0.113.1", "vpn": "wireguard", "auto": True,
                                      "target": "JP-FREE-3"} if VPN_STATE == "wgauto" else None) if mode == "vpn" else None},
    }


# The mocked Python texts above, in Spanish (what openhop_app.py sends when the language is Spanish).
MOCK_ES = {
    "Looking for a free IP": "Buscando una IP libre",
    "Your chat carries on once openhop finds one.": "Tu chat sigue en cuanto openhop encuentre una.",
    "Search stopped": "Búsqueda parada",
    "openhop tells you when free messages are back, around 01:13.":
        "openhop te avisa cuando vuelvan los mensajes gratis, sobre las 01:13.",
    "Everything is working": "Todo funciona",
    "openhop is off": "openhop está apagado",
    "openhop is paused": "openhop está en pausa",
    "It turns back on by itself at 23:10. OpenCode uses your normal connection meanwhile.":
        "Vuelve solo a las 23:10. Mientras, OpenCode usa tu conexión normal.",
    "OpenCode uses your normal connection, with your own IP.": "OpenCode usa tu conexión normal, con tu propia IP.",
    "OpenCode uses your normal connection, with your own IP: no IP changes and no automatic "
    "'continue'. Turn it on with the switch at the top.":
        "OpenCode usa tu conexión normal, con tu propia IP: sin cambios de IP ni 'continue' automático. "
        "Enciéndelo con el interruptor de arriba.",
    "Connected through WARP. It changes IP only at the limit.":
        "Conectado por WARP. Cambia de IP solo al llegar al límite.",
    "Working, with warnings": "Funciona, con avisos",
    "OpenCode works, but something below should be turned on.":
        "OpenCode funciona, pero deberías activar algo de lo que hay abajo.",
    "Auto-rotation is off": "El cambio automático de IP está desactivado",
    "It isn't running, so when you hit the free limit you'll have to get a new IP by hand.":
        "No está en marcha, así que cuando llegues al límite gratis tendrás que cambiar de IP a mano.",
    "Turn on": "Activar",
    "OpenCode needs attention": "OpenCode necesita atención",
    "Fix the problem below and OpenCode will work again.": "Arregla el problema de abajo y OpenCode volverá a funcionar.",
    "OpenCode can't connect right now": "OpenCode no puede conectarse ahora",
    "openhop's background service is stopped, so OpenCode's messages fail.":
        "El servicio de openhop está parado y los mensajes de OpenCode fallan.",
    "Start it": "Iniciarlo",
    "Rotating to a fresh IP…": "Consiguiendo una IP nueva…",
    "This takes about 10–15 seconds. OpenCode will continue automatically.":
        "Tarda unos 10–15 segundos. OpenCode seguirá solo.",
    "Fixing the free limit…": "Arreglando el límite gratis…",
    "OpenCode used up the free messages on this IP. openhop is getting a new one and will send "
    "'continue' for you. No need to do anything. 3 addresses were already used up by other "
    "people, so openhop keeps trying (up to 15).":
        "OpenCode ha gastado los mensajes gratis de esta IP. openhop está consiguiendo otra y enviará "
        "'continue' por ti. No tienes que hacer nada. 3 direcciones ya estaban gastadas por otras personas, "
        "así que openhop sigue probando (hasta 15).",
    "Waiting for a free address": "Esperando una dirección libre",
    "OpenCode's free messages ran out on every address openhop tried. Your chat is paused, "
    "not lost: it continues by itself once an address works.":
        "Los mensajes gratis de OpenCode se han acabado en todas las direcciones que ha probado openhop. "
        "Tu chat está en pausa, no perdido: seguirá solo en cuanto funcione una dirección.",
    "Every address tried was already used up": "Todas las direcciones probadas ya estaban gastadas",
    "Today's free messages on WARP are used up. It retries at 14:05, or try Tor now.":
        "Hoy ya se han gastado los mensajes gratis de WARP. Reintenta a las 14:05, o prueba Tor ya.",
    "Try Tor": "Probar Tor",
    "2 chats are stopped at the free limit": "2 chats están parados en el límite gratis",
    "They hit the free limit and nothing fixed it. Press New IP and openhop continues them.":
        "Llegaron al límite gratis y nada lo arregló. Pulsa IP nueva y openhop los sigue.",
    "Stopped chats need a new IP": "Los chats parados necesitan una IP nueva",
    "openhop gets a new IP and sends 'continue' to them.": "openhop consigue una IP nueva y les envía 'continue'.",
    "New IP": "IP nueva",
    "WARP's addresses were used up, so openhop switched to Tor by itself. It goes back to WARP "
    "after 02:05. OpenCode is connected through the Tor network.":
        "Las direcciones de WARP estaban gastadas, así que openhop ha cambiado a Tor solo. Vuelve a WARP después "
        "de las 02:05. OpenCode está conectado a través de la red Tor.",
    "Free usage limit reached": "Límite de uso gratis alcanzado",
    "OpenCode's free limit was hit for this IP. openhop gets a fresh IP by itself; press Fix to get one right now.":
        "Se ha llegado al límite gratis de OpenCode con esta IP. openhop consigue una IP nueva solo; pulsa Arreglar para cambiarla ahora mismo.",
    "Connection dropped mid-reply": "La conexión se cortó a mitad de respuesta",
    "The connection closed while the model was answering (often during an IP rotation). Just send 'continue' to resume.":
        "La conexión se cerró mientras el modelo respondía (a menudo durante un cambio de IP). Envía 'continue' y seguirá.",
    "OpenCode couldn't reach the local proxy": "OpenCode no pudo llegar al proxy local",
    "Nothing was listening on 127.0.0.1:41987, usually because the background service was stopped or restarting.":
        "No había nada escuchando en 127.0.0.1:41987, normalmente porque el servicio en segundo plano estaba "
        "parado o reiniciándose.",
    "background": "segundo plano",
    "Not running": "Apagado",
    "openhop is under maintenance": "openhop está en mantenimiento",
    "We're fixing how new IPs are picked. Back soon.": "Estamos arreglando cómo se eligen las IPs nuevas. Volvemos pronto.",
}


def localize(obj, lang: str):
    """Swap the mocked English Python texts for Spanish (only strings that are in MOCK_ES)."""
    if lang != "es":
        return obj
    if isinstance(obj, dict):
        return {k: localize(v, lang) for k, v in obj.items()}
    if isinstance(obj, list):
        return [localize(v, lang) for v in obj]
    if isinstance(obj, str):
        return MOCK_ES.get(obj, obj)
    return obj


ERROR_OVERLAY = """<script>
(function () {
  function show(msg) {
    var box = document.getElementById('__errs');
    if (!box) {
      box = document.createElement('pre');
      box.id = '__errs';
      box.style.cssText = 'position:fixed;left:6px;top:6px;z-index:2147483647;max-width:70vw;white-space:pre-wrap;' +
        'background:#b00020;color:#fff;font:12px Consolas,monospace;padding:6px 8px;margin:0';
      (document.body || document.documentElement).appendChild(box);
    }
    box.textContent += msg + '\\n';
  }
  window.addEventListener('error', function (e) { show('JS error: ' + e.message + ' @' + e.lineno); });
  window.addEventListener('unhandledrejection', function (e) { show('Unhandled rejection: ' + (e.reason && e.reason.message || e.reason)); });
  var ce = console.error.bind(console);
  console.error = function () { show('console.error: ' + Array.prototype.join.call(arguments, ' ')); ce.apply(null, arguments); };
})();
</script>"""


# "Report a problem" dialog: mocked backend (report_preview / report_pick_files / send_report ...).
REPORT_SAMPLE = """openhop diagnostic report
Created: 2026-11-16 08:56:10 +0100
App: openhop 3.3.2 (exe) · Python 3.14.0
OS: Windows 11 Home build 26200
Personal data removed on the user's PC: home path, user name, tokens, last part of every IP.

===== Live route check (cloudflare.com/cdn-cgi/trace) =====
  real_ip_leak: False
  proxy_same_as_direct: False
  routes:
    direct:            warp: off  colo: MAD  ip: 203.0.113.x
    warp_socks_40000:  warp: on   colo: MAD  ip: 2a09:bac5:499:a82::x
    local_proxy_41987: warp: on   colo: MAD  ip: 2a09:bac5:499:a82::x

===== Cloudflare WARP =====
Status update: Connected
(user set)	Mode: WarpProxy on port 40000
(consumer overrides)	WARP tunnel protocol: MASQUE

===== Auto-rotate state (guard/state.json) =====
  hops: 12
  failed_hops: 0
  blacklist_count: 9
  last_hop_age: 17min ago

===== guard.log (last 200 lines) =====
11-16 08:38:31 wall detected — rotating WARP /64 (was: 2a09:bac5:310b:3632::x)
11-16 08:38:35 rotated #12: 2a09:bac5:310b:3632::x -> 2a09:bac5:310a:3632::x ✓
"""


def report_mock_script(modal: str) -> str:
    files = [{"name": "screenshot-limit.png", "size": 412_331}, {"name": "opencode-extra.log", "size": 88_204}]
    send = ({"ok": False, "code": "rate_limited",
             "message": "Too many reports from here right now. Please try again in a little while."}
            if modal == "report-error" else {"ok": True, "code": "sent"})
    api = (
        "<script>(function(){var a=window.pywebview.api;"
        "a.report_preview=async function(){return {ok:true,text:%s,size:%d,summary:{}};};"
        "a.report_clear_files=async function(){return {ok:true,files:[],total:0};};"
        "a.report_pick_files=async function(){return {ok:true,files:%s,total:500535};};"
        "a.report_remove_file=async function(){return {ok:true,files:[],total:0};};"
        "a.send_report=async function(){return %s;};"
        "})();</script>"
        % (json.dumps(REPORT_SAMPLE), len(REPORT_SAMPLE.encode("utf-8")), json.dumps(files), json.dumps(send))
    )
    if not modal:
        return api
    steps = ["window.__openReport && window.__openReport();"]
    if modal in ("report-files", "report-sent", "report-error"):
        steps.append("document.getElementById('reportDesc').value='The chat keeps stopping with the limit message, "
                     "even right after a new IP.';document.getElementById('reportContact').value='mydiscordname';"
                     "document.getElementById('reportAttach').click();")
    if modal == "report-files":
        steps.append("document.getElementById('reportPreview').open=true;")
    if modal in ("report-sent", "report-error"):
        steps.append("setTimeout(function(){document.getElementById('reportSend').click();},150);")
    return api + "<script>setTimeout(function(){%s},900);</script>" % "".join(steps)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--state", choices=("ok", "off", "pause", "warn", "bad", "busy", "fixing", "paused", "search_off", "stuck",
                                        "autotor"),
                    default="ok", help="autotor: use with --mode tor (openhop switched to Tor by itself); "
                                       "pause: switched off for 30 min (paused: waiting for a free address)")
    ap.add_argument("--mode", choices=("warp", "tor", "custom", "clean", "vpn"), default="warp", help="connection type")
    ap.add_argument("--vpn", choices=("on", "off", "wait", "wg", "wgauto"), default="on", help="with --mode vpn: VPN state")
    ap.add_argument("--view", choices=("simple", "advanced", "ranking"), default=None,
                    help="default: advanced when --tab is given (logs are Advanced-only), otherwise simple")
    ap.add_argument("--tab", default=None, help="log tab to open: guard | keeper | opencode | blacklist")
    ap.add_argument("--page", choices=("index", "notify", "tray"), default="index")
    ap.add_argument("--notice", choices=("problem", "hop", "update", "info"), default="problem",
                    help="notify page: which variant to show")
    ap.add_argument("--notices", choices=("none", "banners", "popup", "block", "block_soft", "maint_notice", "ads", "ad_popup", "ad_video", "ad_pinned", "ad_mix1", "ad_mix2"), default="none",
                    help="mock announcements / maintenance from the openhop dev team")
    ap.add_argument("--size", default="1180x790")
    ap.add_argument("--turbo", choices=tuple(TURBO_STATES), default="skipped",
                    help="openhop Turbo state (on = no skips yet, skipped = a few today, off = switch off)")
    ap.add_argument("--turbo-peak", action="store_true", help="freeze the moment Turbo turns on (its effect at full)")
    ap.add_argument("--save-html", default="", help="write a live, clickable demo page (animations on, switches "
                    "remember what you click) to this path instead of taking a screenshot")
    ap.add_argument("--demo-title", default="", help="with --save-html: the page's <title>")
    ap.add_argument("--turbo-intro", choices=("show", "hide"), default="show",
                    help="Turbo's 1-2-3 'how it works' strip (hidden once the user pressed Got it)")
    ap.add_argument("--eval", default="", help="JavaScript to run ~1 s after the page loaded (e.g. open a dialog)")
    ap.add_argument("--update", action="store_true", help="mock a downloaded update waiting (shows the update bar)")
    ap.add_argument("--post", action="store_true", help="mock 'just updated + checks passed' (shows the other bar)")
    ap.add_argument("--html", default="", help="index.html to render (default: src/ui/index.html). "
                    "The website build passes the committed copy here.")
    ap.add_argument("--version", default="", help="version shown in the title bar (default: VERSION in ouc_common.py)")
    ap.add_argument("--scale", type=float, default=1.0, help="device pixel ratio, e.g. 2 for a sharp image")
    ap.add_argument("--modal", choices=("report", "report-files", "report-sent", "report-error"), default="",
                    help="open the Report-a-problem dialog (empty, with files + preview, sent, or rate-limited)")
    ap.add_argument("--lang", choices=("en", "es"), default="en", help="UI language (what Python would pass in)")
    ap.add_argument("--rank", choices=("in", "out", "review"), default="in",
                    help="ranking view: joined / not joined / joined but in review (use with --view ranking)")
    ap.add_argument("--out", default=str(pathlib.Path(tempfile.gettempdir()) / "openhop_preview.png"))
    args = ap.parse_args()
    TURBO_MOCK["synced"] = TURBO_MOCK["last_ok"] = time.time() - 240   # "up to date · 4 min ago"
    TURBO_MOCK.update(TURBO_STATES[args.turbo])

    edge = next((e for e in EDGE_CANDIDATES if pathlib.Path(e).is_file()), None)
    if not edge:
        raise SystemExit("Microsoft Edge not found (needed for headless screenshots).")

    if args.page == "notify":
        return shoot_notify(edge, args)
    if args.page == "tray":
        return shoot_tray(edge, args)
    view = args.view or ("advanced" if args.tab else "simple")

    html = (pathlib.Path(args.html) if args.html else ROOT / "src" / "ui" / "index.html").read_text(encoding="utf-8")
    global VPN_STATE
    VPN_STATE = args.vpn
    state = localize(mock_state(args.state, args.mode), args.lang)
    state["version"] = args.version or _own_version()
    settings = {
        "close_to_tray": True, "start_with_windows": True, "notify_problems": True, "notify_hops": True,
        "notify_updates": False, "desktop_brand": True, "opencode_plugin": True, "opencode_extras": True, "hide_limit_banner": True, "auto_update": True, "share_usage": True, "auto_tor": True, "turbo": args.turbo != "off", "new_chat_on_limit": True,
        "tray_available": True, "language": "auto", "ui_lang": args.lang,
    }
    post = None
    if args.post:
        post = {"at": int(time.time()), "from": "3.3.1", "to": "3.3.2", "version": "3.3.2",
                "ok": True, "passed": 8, "total": 8, "checks": []}
    update = {"ready": bool(args.update), "can_install": True, "available": bool(args.update or args.post),
              "latest": "3.3.2" if args.post else "3.1.2", "current": "3.3.2" if args.post else "3.1.1",
              "error": "", "post": post}
    # Realistic token totals for the TOKEN USAGE card (roughly this PC's real opencode.db numbers).
    tokens = {"ok": True, "total": 530_997_813, "input": 12_343_391, "output": 2_053_878,
              "cache_read": 516_600_544, "cache_write": 0, "reasoning": 2_542_823, "cost": 0.0,
              "sessions": 30, "projects": 9, "updated": int(time.time()) - 120}
    mock = (
        ERROR_OVERLAY
        + ("<script>try { localStorage.setItem('openhop.turboIntro', '1'); } catch (e) {}</script>"
           if args.turbo_intro == "hide" else "")
        + "<script>try { localStorage.setItem('openhop.view', %s); } catch (e) {}"
        "window.pywebview = { api: new Proxy({ get_state: async () => (%s), "
        "get_app_settings: async () => (%s), get_update_state: async () => (%s), "
        "get_token_stats: async () => (%s), get_notices: async () => (%s), detect_vpns: async () => (%s), "
        "%s }, "
        "{ get: (o, k) => o[k] || (async () => ({ ok: true, message: 'mock' })) }) };</script>"
        % (json.dumps(view), json.dumps(state), json.dumps(settings),
           json.dumps(update), json.dumps(tokens), json.dumps(localize(mock_notices(args.notices, args.lang), args.lang)),
           mock_vpns(), mock_rank(args.rank))
    )
    html = html.replace('/*OPENHOP_LANG*/"en"', json.dumps(args.lang), 1)
    # A screenshot is one frame: with transitions on, Edge can capture the status card and switches halfway
    # through their colour change (blue card, grey toggles). Show the final state straight away.
    if args.save_html:
        # A demo someone clicks through: keep the motion, and let the switches remember their new value.
        mock += ("<script>(function(){var a=window.pywebview.api,S=%s;"
                 "a.get_app_settings=async function(){return S;};"
                 "a.set_app_setting=async function(k,v){S[k]=v;return {ok:true,message:''};};})();</script>"
                 % json.dumps(settings))
        html = html.replace("</head>", mock + "</head>", 1)
        es = args.lang == "es"
        note = ("DEMO · TURBO",
                "Apaga y enciende el interruptor de Turbo para ver el efecto." if es
                else "Turn the Turbo switch off and on to see the effect.",
                "Repetir el efecto" if es else "Play it again")
        html = html.replace("</body>", (
            "<div id='demoNote' style='position:fixed;left:14px;bottom:44px;z-index:50;max-width:300px;padding:10px 12px;"
            "background:#24262b;border:1px solid rgba(242,179,24,.45);border-radius:3px;font:12.5px Inter,Segoe UI,sans-serif;"
            "color:#ecebe4;box-shadow:0 6px 18px rgba(0,0,0,.4)'><div style='font:700 11px Bahnschrift,Segoe UI,sans-serif;"
            "letter-spacing:1px;color:#f7cc5c;margin-bottom:4px'>%s</div><div style='color:#a8a59b;margin-bottom:8px'>%s</div>"
            "<button id='demoReplay' class='btn btn-sm btn-primary'>%s</button></div>"
            "<script>document.getElementById('demoReplay').onclick=function(){var c=document.getElementById('chkTurbo');"
            "if(c.checked){c.checked=false;c.dispatchEvent(new Event('change'));}"
            "setTimeout(function(){c.checked=true;c.dispatchEvent(new Event('change'));},350);};</script></body>") % note, 1)
        if args.demo_title:
            html = re.sub(r"<title>.*?</title>", "<title>%s</title>" % args.demo_title, html, count=1, flags=re.S)
    else:
        html = html.replace("</head>", NO_MOTION + mock + "</head>", 1)
    html = html.replace("</head>", report_mock_script(args.modal) + "</head>", 1)
    if args.tab:
        html = re.sub(r'let activeTab = "[a-z]+";', f'let activeTab = "{args.tab}";', html, count=1)
    if args.turbo_peak:
        html = html.replace("</body>", "<script>document.body.classList.add('tb-peak');</script></body>", 1)
    if args.eval:
        html = html.replace("</body>", "<script>setTimeout(function () { %s }, 1000);</script></body>" % args.eval, 1)

    if args.save_html:
        pathlib.Path(args.save_html).write_text(html, encoding="utf-8")
        print(args.save_html)
        return 0
    shoot(edge, html, args.size, args.out, args.scale)
    return 0


def mock_rank(kind: str) -> str:
    """JS object members for the rank_* API (made-up handles and numbers)."""
    now = int(time.time())
    joined = kind != "out"
    status = {"ok": True, "joined": joined, "handle": "bernat" if joined else "", "paused": False,
              "last_sync": now - 1500, "last_result": "ok", "next_at": now + 5700, "review": kind == "review"}
    names = ["nightshift", "pixelmonk", "bernat", "tokyo_dev", "lunaria", "kraken.io", "m4rta", "dev-oso", "zeta", "quokka"]
    vals = [48_200_000, 31_900_000, 22_700_000, 19_100_000, 12_400_000, 8_800_000, 5_300_000, 2_100_000, 900_000, 120_000]
    rows = [{"rank": i + 1, "handle": n, "value": v} for i, (n, v) in enumerate(zip(names, vals))]
    if kind == "review":
        rows = [r for r in rows if r["handle"] != "bernat"]
        for i, r in enumerate(rows):
            r["rank"] = i + 1
    me = {"handle": "bernat", "value": 22_700_000, "rank": 3, "status": "review" if kind == "review" else "ok"} if joined else None
    board = {"ok": True, "kind": "nocache", "period": "week", "week": "2026-11-16", "rows": rows, "total": 37, "me": me,
             "community": {"week": "2026-11-16", "people": 37, "nocache": 214_000_000, "cache": 6_100_000_000, "msgs": 48_210,
                           "ips": 1_204, "models": [{"id": "deepseek-v4.1-flash-free", "tokens": 120_000_000}],
                           "peak": {"hour_utc": 18, "tokens": 30_000_000}, "record": {"output": 61_532, "handle": "pixelmonk"}},
             "community_all": {"people": 52, "nocache": 1_380_000_000, "cache": 41_200_000_000, "ips": 6_870,
                               "models": [{"id": "deepseek-v4.1-flash-free", "tokens": 610_000_000}],
                               "record": {"output": 61_532, "handle": "pixelmonk"}}}
    me_full = {"ok": True, "account": "a123", "handle": "bernat", "status": me["status"] if me else "ok", "created": now * 1000,
               "handle_change_at": now * 1000 + 3 * 86400_000, "week": "2026-11-16",
               "totals": {"week": {"nocache": 22_700_000, "cache": 640_000_000, "ips": 64}, "all": {"nocache": 22_700_000, "cache": 640_000_000, "ips": 64}},
               "devices": [{"id": "d1", "label": "Windows PC", "created": 0, "last_seen": (now - 1500) * 1000, "this": True},
                           {"id": "d2", "label": "Laptop", "created": 0, "last_seen": (now - 26 * 3600) * 1000, "this": False}],
               "devices_max": 5, "next_in": 7200}
    fun = {"ok": True, "empty": False, "msgs": 6125, "nocache": 16_964_207, "cache": 619_807_311, "week_nocache": 2_285_150,
           "cache_pct": 98, "speed": 47, "longest": 17_584, "streak": 4, "days_active": 4,
           "best_day": {"date": "2026-11-15", "tokens": 13_176_151}, "fav_hour": 19, "hour_kind": "evening",
           "fav_model": "deepseek-v4.1-flash-free", "quijotes": 33.9, "hops": 64, "good_hops": 9}
    return ("rank_recovery_code: async () => ({ok:true,code:'K7QM-R3XD-9HTB'}), rank_status: async () => (%s), rank_board: async () => (%s), rank_me: async () => (%s), rank_stats: async () => (%s)"
            % (json.dumps(status), json.dumps(board), json.dumps(me_full), json.dumps(fun)))


def mock_notices(kind: str, lang: str = "en") -> dict:
    now = int(time.time())
    m = {"mode": "off"}
    notices = []
    if kind == "banners":
        notices = [
            {"id": "n1", "style": "stripes", "title": "Works in progress tonight",
             "body": "Between 23:00 and 23:30 openhop may rotate slower than usual.", "link": "https://openhop.cfd/",
             "link_label": "Details", "show": "banner", "dismissible": True},
            {"id": "n2", "style": "success", "title": "3.3.7 is out", "body": "Clearer notices while openhop fixes the free limit.",
             "link": "", "link_label": "", "show": "banner", "dismissible": True},
            {"id": "n3", "style": "danger", "title": "OpenCode is down for everyone",
             "body": "It isn't openhop: opencode.ai itself isn't answering. Nothing to do on your side.",
             "link": "", "link_label": "", "show": "banner", "dismissible": False},
        ]
    elif kind == "popup":
        notices = [{"id": "p1", "style": "stripes", "title": "Heads up",
                    "body": "WARP addresses are very busy today. If the limit keeps coming back, try Tor in Advanced.",
                    "link": "https://openhop.cfd/", "link_label": "Read more", "show": "popup", "dismissible": True}]
    elif kind in ("ads", "ad_popup", "ad_video", "ad_pinned", "ad_mix1", "ad_mix2"):
        # Logos/poster from tools/preview_assets (in the real app they come from openhop.cfd/ad-media/).
        assets = pathlib.Path(__file__).resolve().parent / "preview_assets"

        def data_uri(name):
            f = assets / name
            return "data:image/png;base64," + base64.b64encode(f.read_bytes()).decode() if f.is_file() else ""
        popup = kind in ("ad_popup", "ad_video", "ad_mix1", "ad_mix2")
        # Generic, made-up advertisers (no real brands): the advertisers' page uses these screenshots.
        ad1 = {"kind": "ad", "id": "n_gpuhours1", "style": "plain", "title": "H100 GPUs by the hour, from $1.49",
               "title_es": "GPUs H100 por horas, desde 1,49 $", "body": "Ready in 30 seconds. Pay by the minute, no contracts.",
               "body_es": "Listas en 30 segundos. Pagas por minuto, sin permanencia.", "link": "https://openhop.cfd/go/n_gpuhours1",
               "link_label": "Try it", "link_label_es": "Probar", "show": "popup" if popup else "banner",
               "dismissible": True, "pinned": kind == "ad_pinned", "logo": data_uri("gpu-logo.png")}
        if kind == "ad_video":
            poster = assets / "gpu-poster.webp"
            ad1["video"] = {"hd": "missing-hd.mp4", "sd": "", "poster": poster.as_uri() if poster.is_file() else ""}
        ad2 = {"kind": "ad", "id": "n_apikey01", "style": "plain", "title": "One API key for every AI model",
               "title_es": "Una clave de API para todos los modelos de IA",
               "body": "Claude, GPT and Gemini behind one endpoint. Free credits to start.",
               "body_es": "Claude, GPT y Gemini en una sola dirección. Créditos gratis para empezar.",
               "link": "https://openhop.cfd/go/n_apikey01", "link_label": "Get a key", "link_label_es": "Conseguir clave",
               "show": "banner", "dismissible": True, "logo": data_uri("api-logo.png")}
        ad3 = {"kind": "ad", "id": "n_vpsbox01", "style": "plain", "title": "8 GB VPS for $4 a month",
               "title_es": "VPS de 8 GB por 4 $ al mes", "body": "NVMe disks, 20 locations, ready in a minute.",
               "body_es": "Discos NVMe, 20 ubicaciones, listo en un minuto.", "link": "https://openhop.cfd/go/n_vpsbox01",
               "link_label": "See plans", "link_label_es": "Ver planes", "show": "banner", "dismissible": True,
               "logo": data_uri("vps-logo.png")}
        # ad_mix1/ad_mix2: a pop-up ad plus 1 or 2 banner ads at the same time (to compare how many slots to sell).
        notices = {"ad_mix1": [ad1, ad2], "ad_mix2": [ad1, ad2, ad3]}.get(kind) or ([ad1] if popup else [ad1, ad2])
        for n in notices:  # what notices.current() does: the Spanish text when there is one, no *_es fields
            for k in ("title", "body", "link_label"):
                es_text = n.pop(f"{k}_es", "")
                if lang == "es" and es_text:
                    n[k] = es_text
    elif kind in ("block", "block_soft", "maint_notice"):
        m = {"mode": "notice" if kind == "maint_notice" else kind,
             "title": "openhop is under maintenance", "message": "We're fixing how new IPs are picked. Back soon.",
             "until": now + 3600, "link": "https://openhop.cfd/", "overridden": False}
    return {"maintenance": m, "notices": notices, "lang": lang}


def _own_version() -> str:
    m = re.search(r'^VERSION = "([^"]+)"', (ROOT / "src" / "ouc_common.py").read_text(encoding="utf-8"), re.M)
    return m.group(1) if m else ""


def shoot_notify(edge: str, args) -> int:
    """Notification popup on a desktop-like backdrop (the real page background is transparent)."""
    html = (ROOT / "src" / "ui" / "notify.html").read_text(encoding="utf-8")
    backdrop = "<style>html{background:linear-gradient(135deg,#3b4a5e,#26313f)!important}</style>"
    html = html.replace("</head>", ERROR_OVERLAY + backdrop + "</head>", 1)
    html = html.replace("</body>", "<script>window.__previewNotice && window.__previewNotice(%s, %s);</script></body>"
                        % (json.dumps(args.notice), json.dumps(args.lang)), 1)
    shoot(edge, html, args.size if args.size != "1180x790" else "640x200", args.out)
    return 0


def shoot_tray(edge: str, args) -> int:
    """Tray menu (280x362) on a desktop-like backdrop, with a mocked renderMenu() call."""
    st = localize(mock_state(args.state, args.mode), args.lang)
    h = st["health"]
    menu = {"status": h["status"], "title": h["title"], "sub": h["sub"],
            "hops": st["stats"]["hops"], "last_hop": st["stats"]["last_hop"], "lang": args.lang}
    html = (ROOT / "src" / "ui" / "traymenu.html").read_text(encoding="utf-8")
    backdrop = ("<style>html{background:linear-gradient(135deg,#3b4a5e,#26313f)!important;width:auto!important;"
                "height:auto!important}body{width:auto!important;height:auto!important;padding:24px}</style>")
    html = html.replace("</head>", ERROR_OVERLAY + backdrop + "</head>", 1)
    html = html.replace("</body>", "<script>renderMenu(%s);</script></body>" % json.dumps(menu), 1)
    shoot(edge, html, args.size if args.size != "1180x790" else "560x420", args.out)
    return 0


def shoot(edge: str, html: str, size: str, out: str, scale: float = 1.0) -> None:
    work = pathlib.Path(tempfile.mkdtemp(prefix="openhop_preview_"))
    page = work / "preview.html"
    page.write_text(html, encoding="utf-8")
    w, h = size.split("x")
    shot = pathlib.Path(out)
    shot.unlink(missing_ok=True)
    subprocess.run(
        [edge, "--headless=new", "--disable-gpu", "--hide-scrollbars", f"--user-data-dir={work / 'profile'}",
         f"--window-size={w},{h}", f"--force-device-scale-factor={scale:g}", "--virtual-time-budget=3000", f"--screenshot={out}", page.as_uri()],
        capture_output=True, timeout=90,
    )
    # Newer Edge (158+) returns before the headless browser has written the file: wait until it's there and stable.
    deadline, last = time.time() + 60, -1
    while time.time() < deadline:
        size_now = shot.stat().st_size if shot.is_file() else -1
        if size_now > 0 and size_now == last:
            break
        last = size_now
        time.sleep(0.5)
    print(out)


if __name__ == "__main__":
    raise SystemExit(main())
