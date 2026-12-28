"""Run the post-update checks without starting openhop or touching its installed files."""
import json
import os
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from unittest.mock import patch

with tempfile.TemporaryDirectory(prefix="openhop-post-update-") as test_dir:
    with (patch.dict(os.environ, {"LOCALAPPDATA": test_dir, "XDG_DATA_HOME": test_dir}),
          patch.object(sys, "argv", [sys.argv[0], "--doctor"])):
        sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
        import openhop_app as app
        import updater


class PostUpdateChecks(unittest.TestCase):
    def setUp(self):
        tmp = self.enterContext(tempfile.TemporaryDirectory())
        root = Path(tmp)
        self.api = object.__new__(app.AvatarControlApi)
        self.api._tray = None
        self.api._post_update_lock = threading.Lock()
        stamp = root / "worker_version.txt"
        stamp.write_text("new-workers", encoding="utf-8")
        self.enterContext(patch.multiple(app, DEST_DIR=root, _STAMP_FILE=stamp,
                                         _bundle_fingerprint=lambda: "new-workers",
                                         _settings_intact=lambda: (True, "Settings load"),
                                         _is_mutex_held=lambda name: True))
        self.enterContext(patch.multiple(updater, UPDATE_DIR=root, LAST_CHECK=root / "last_check.json",
                                         ORIGINAL_CHECK=root / "last_update_check.json",
                                         JUST_UPDATED=root / "just_updated.json", frozen=lambda: True,
                                         own_sha=lambda: "expected"))

    def mark_update(self):
        updater.JUST_UPDATED.write_text(json.dumps({
            "from": "4.0.2", "to": app.VERSION, "at": int(app.time.time()), "sha256": "expected",
        }), encoding="utf-8")

    def test_startup_retries_actual_connection(self):
        self.mark_update()
        with (patch.object(app, "_port_open", side_effect=[False, True, True]),
              patch.object(app, "_probe_http", side_effect=[(False, "upstream"), (True, "ok")]) as probe,
              patch.object(app.time, "sleep")):
            report = self.api.run_post_update_checks(notify=True)
        self.assertTrue(report["ok"])
        self.assertEqual(report["total"], 8)
        self.assertEqual(updater.post_update_report(original=True), report)
        self.assertEqual(probe.call_count, 2)
        probe.assert_called_with(app.PROBE_URL, f"http://127.0.0.1:{app.SERVICE_PROXY_PORT}")

    def test_manual_checks_keep_original_and_verify_file_again(self):
        self.mark_update()
        with patch.object(app, "_port_open", return_value=False):
            original = self.api.run_post_update_checks()
        self.assertFalse(original["ok"])
        with (patch.object(app, "_port_open", return_value=True),
              patch.object(app, "_probe_http", return_value=(True, "ok")),
              patch.object(updater, "own_sha", return_value="different")):
            manual = self.api.run_post_update_checks()
        self.assertEqual([c["key"] for c in manual["checks"] if not c["ok"]], ["file"])
        self.assertEqual(manual["total"], 8)
        self.assertEqual(updater.post_update_report(original=True), original)
        self.assertEqual(updater.post_update_report(), manual)

    def test_open_port_does_not_pass_connection(self):
        with (patch.object(app, "_port_open", return_value=True),
              patch.object(app, "_probe_http", return_value=(False, "timeout"))):
            result = self.api.run_update_checks()
        self.assertFalse(result["ok"])
        self.assertEqual([c["key"] for c in result["report"]["checks"] if not c["ok"]], ["connection"])
        self.assertIn("opencode.ai", result["message"])


if __name__ == "__main__":
    unittest.main()
