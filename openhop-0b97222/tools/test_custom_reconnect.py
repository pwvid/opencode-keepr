"""Check custom-proxy reconnects and exit detection without starting the app or accessing the network."""

import io
import os
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest.mock import MagicMock, Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
with patch.object(sys, "argv", [sys.argv[0], "--doctor"]):
    import openhop_app as app
    import openhop_tray as tray
    import ouc_common as common
    import proxy_chain as chain
    import zen_proxy as proxy
    import zen_guard as guard


FIRST = "http://test-type=dch:fake@proxy.example:6500"
SECOND = "http://other-type=dch:fake@proxy.example:6500"


class CustomReconnectTests(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.epoch = root / "egress_epoch"
        self.index = root / "custom_proxy_index.txt"
        self.enterContext(patch.multiple(chain, LANE_DIR=root, ensure_dirs=lambda: None,
                                        EGRESS_CONFIG_FILE=root / "egress_mode.json", PROXY_INDEX_FILE=self.index))
        self.enterContext(patch.object(common, "EGRESS_EPOCH_FILE", self.epoch))
        self.api = object.__new__(app.AvatarControlApi)
        self.api._incident_lock = threading.Lock()
        self.api._incident = {"phase": "fixing"}
        self.api._refresh_egress_async = Mock()
        self.api._refresh_probe_async = Mock()

    def test_paste_and_save_closes_the_old_tunnel(self):
        self.assertTrue(self.api.set_egress_mode("custom", FIRST, "http")["ok"])
        self.assertTrue(self.epoch.is_file())
        self.assertEqual(self.api._incident, {})
        self.api._refresh_egress_async.assert_called_once_with(force=True)

    def test_main_button_reconnects_a_single_proxy(self):
        chain.set_egress_config("custom", FIRST, "http")
        with patch.object(common, "is_openhop_off", return_value=False):
            self.assertTrue(self.api.hop_now()["ok"])
        self.assertTrue(self.epoch.is_file())
        self.assertEqual(self.index.read_text(), "0")

    def test_next_proxy_advances_the_list_and_reconnects(self):
        chain.set_egress_config("custom", "\n".join((FIRST, SECOND)), "http")
        self.assertTrue(self.api.rotate_custom_proxy()["ok"])
        self.assertTrue(self.epoch.is_file())
        self.assertEqual(self.index.read_text(), "1")

    def test_invalid_proxy_leaves_the_connection_alone(self):
        chain.set_egress_config("custom", "invalid", "http")
        self.assertFalse(self.api.rotate_custom_proxy()["ok"])
        self.assertFalse(self.epoch.exists())

    def test_exit_check_uses_the_selected_proxy_without_switching(self):
        chain.set_egress_config("custom", "\n".join((FIRST, SECOND)), "http")
        self.index.write_text("1", encoding="utf-8")
        response = MagicMock(status=200)
        response.read.return_value = b"203.0.113.12\n"
        response.__enter__.return_value = response
        with (patch.object(chain, "open_http_proxy_tunnel") as tunnel,
              patch("ssl.create_default_context"),
              patch("http.client.HTTPSConnection") as https):
            https.return_value.getresponse.return_value = response
            self.assertEqual(common.get_egress_v6(timeout=3), "203.0.113.12")
        tunnel.assert_called_once_with("api64.ipify.org", 443, "proxy.example", 6500, timeout=3,
                                       username="other-type=dch", password="fake")
        self.assertEqual(self.index.read_text(), "1")

    def test_failed_exit_check_does_not_try_another_route(self):
        chain.set_egress_config("custom", "\n".join((FIRST, SECOND)), "http")
        with (patch.object(chain, "open_http_proxy_tunnel", side_effect=OSError) as tunnel,
              patch("ssl.create_default_context"),
              patch("http.client.HTTPSConnection")):
            self.assertEqual(common.get_egress_v6(), "")
        tunnel.assert_called_once()
        self.assertEqual(self.index.read_text(), "0")

    def test_strict_mode_surfaces_custom_proxy_failure(self):
        chain.set_egress_config("custom", FIRST, "http")
        with (patch.dict(os.environ, {"OUC_STRICT_PROXY": "1"}),
              patch.object(chain, "open_http_proxy_tunnel", side_effect=OSError),
              patch.object(proxy, "_open_warp_direct") as fallback):
            with self.assertRaises(ConnectionRefusedError):
                proxy._open_upstream("opencode.ai", 443, Mock())
        fallback.assert_not_called()

    def test_custom_proxy_error_is_visible_without_warp_fallback(self):
        chain.set_egress_config("custom", FIRST, "http")
        handler_cls = proxy._make_handler(Mock())
        handler = object.__new__(handler_cls)
        handler.rfile = io.BytesIO(b"CONNECT opencode.ai:443 HTTP/1.1\r\n\r\n")
        handler.wfile = io.BytesIO()
        with (patch.object(chain, "open_http_proxy_tunnel", side_effect=ConnectionError("HTTP/1.1 407 Proxy Authentication Required")),
              patch.object(proxy, "_is_strict", return_value=False),
              patch.object(proxy, "_open_warp_direct") as fallback):
            handler.handle()
        self.assertIn(b"503 Custom proxy authentication failed", handler.wfile.getvalue())
        fallback.assert_not_called()


class OwnConnectionStatusTests(unittest.TestCase):
    def setUp(self):
        self.api = object.__new__(app.AvatarControlApi)
        self.api._incident_lock = threading.Lock()
        self.api._incident = {}
        self.api._startup_note = None
        self.api._stuck_chats = Mock(return_value=[])
        self.api._failed_continues = Mock(return_value={})
        self.enterContext(patch.object(app, "_opencode_service_failed", return_value=False))
        self.enterContext(patch("notices.blocked", return_value=False))

    def health(self, mode, code="ok", **kw):
        egress = {"mode": mode, "custom_valid": True, "vpn_name": "Test VPN", "vpn_connected": True}
        return self.api._build_health(warp_installed=False, warp_connected=False, rotating=False,
                                      egress=egress, keeper_running=True, guard_running=True,
                                      proxy_listening=True, svc_wired=True, installed=True,
                                      recent_errors=[], probe={"code": code, "ok": code == "ok"}, **kw)

    def test_proxy_authentication_is_distinct_from_a_quota_error(self):
        with patch.object(app, "_recent_wall_times", return_value=[]):
            health = self.health("custom", "custom_auth")
        self.assertEqual(health["status"], "bad")
        self.assertTrue(any("login" in issue["title"] or "credenciales" in issue["title"] for issue in health["issues"]))
        self.assertNotIn("warp", str(health).lower())

    def test_vpn_quota_points_to_the_vpn_app(self):
        with patch.object(app, "_recent_wall_times", return_value=[int(time.time())]):
            health = self.health("vpn")
        self.assertEqual(health["status"], "warn")
        self.assertEqual(health["route_limit"]["fix"], "open_vpn")
        self.assertNotIn("warp", str(health).lower())

    def test_custom_pause_explains_retry_without_claiming_a_new_ip(self):
        now = int(time.time())
        with patch.object(app, "_recent_wall_times", return_value=[now]):
            health = self.health("custom", guard_backoff=now + 180, guard_failed=3,
                                 custom_reconnect={"at": now, "status": "limited"})
        incident = health["incident"]
        self.assertEqual(incident["reconnect"]["status"], "limited")
        self.assertEqual(incident["phase"], "paused")
        self.assertEqual(health["issues"][0]["fix"], "hop")
        self.assertNotIn("were already used up", str(health))

    def test_tray_notices_for_custom_reconnect_and_pause(self):
        controller = object.__new__(tray.Tray)
        controller._inc_seen = (0, "none")
        controller._custom_retry_seen = (0, "")
        controller.notify = Mock()
        event = {"mode": "custom", "id": 1, "phase": "fixing", "reconnect": {"at": 100, "status": "chat_retry"}}
        controller._incident_notices(event, True)
        controller._incident_notices(event, True)
        self.assertEqual(controller.notify.call_count, 1)
        self.assertEqual(controller.notify.call_args.kwargs["key"], "custom:chat_retry")
        controller._incident_notices({**event, "phase": "paused"}, True)
        self.assertEqual(controller.notify.call_args.kwargs["action"], "hop")

    def test_proxy_guard_retries_the_real_chat_instead_of_a_probe(self):
        now = int(time.time())
        state = {"pending": {"chat": now}, "custom_reconnect": {"at": now, "status": "connecting"}}
        with (patch.object(guard, "_egress_mode", return_value="custom"), patch.object(guard, "_save_state"),
              patch.object(guard, "append_log"),
              patch.object(guard, "_resumable", return_value=["chat"]), patch.object(guard.time, "sleep"),
              patch.object(guard, "_test_ip_first") as probe, patch.object(guard, "_usage"),
              patch("auto_resume.clear_opencode_free_limit"), patch("auto_resume.is_auto_resume_enabled", return_value=True),
              patch("auto_resume.resume_active_session", return_value=(True, "started")) as resume):
            guard._dispatch_auto_resume(state)
        probe.assert_not_called()
        resume.assert_called_once_with(["chat"])
        self.assertEqual(state["custom_reconnect"]["status"], "chat_retry")

    def test_proxy_guard_pauses_after_three_quota_returns(self):
        now = int(time.time())
        state = {"failed_hops": 2, "last_ok_hop": now - 10, "custom_reconnect": {"at": now - 10, "status": "chat_retry"}}
        with (patch.object(guard, "_egress_mode", return_value="custom"), patch.object(guard, "_save_state"),
              patch.object(guard, "append_log"), patch.object(guard, "_usage")):
            self.assertTrue(guard._note_wall(state, now))
        self.assertEqual(state["custom_reconnect"]["status"], "limited")
        self.assertEqual(state["backoff_until"], now + guard.BACKOFF_SECONDS)


if __name__ == "__main__":
    unittest.main()
