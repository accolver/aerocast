"""Exercise registration without touching a real browser or registry."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import MagicMock, patch

if __package__:
    from . import install
else:
    import install


class WindowsSetup(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.local = Path(directory.name).resolve()
        self.root = self.local / "AeroCastBrowser"
        self.registry = MagicMock(KEY_WOW64_32KEY=512, KEY_SET_VALUE=2)
        for context in [
            patch.dict(os.environ, LOCALAPPDATA=str(self.local)),
            patch.dict(sys.modules, winreg=self.registry),
            patch.object(sys, "version_info", (3, 13)),
            patch("builtins.print"),
        ]:
            context.start()
            self.addCleanup(context.stop)

    def registration(self, key):
        self.registry.CreateKeyEx.assert_called_once_with(
            self.registry.HKEY_CURRENT_USER,
            rf"Software\{key}\NativeMessagingHosts\local.aerocast.browser",
            0, 514,
        )
        _, name, _, kind, path = self.registry.SetValueEx.call_args.args
        self.assertEqual((name, kind), ("", self.registry.REG_SZ))
        manifest = Path(path)
        self.assertEqual(manifest.parent, self.root)
        return json.loads(manifest.read_bytes())

    def test_unpacked_first_then_register_one_origin_with_installed_host(self):
        install.main(["chrome"], windows=True)
        self.registry.CreateKeyEx.assert_not_called()
        extension = json.loads((self.root / "chrome/manifest.json").read_bytes())
        self.assertTrue(set(extension["permissions"]).isdisjoint(["history", "tabs", "bookmarks"]))
        self.assertEqual(extension["incognito"], "not_allowed")
        host = self.local / "Programs/AeroCast/aerocast-browser-host.exe"
        host.parent.mkdir(parents=True)
        host.touch()
        install.main(["chrome", "a" * 32], windows=True)
        registration = self.registration(r"Google\Chrome")
        self.assertEqual(Path(registration["path"]), host)
        self.assertEqual(registration["allowed_origins"], [f"chrome-extension://{'a' * 32}/"])
        self.assertNotIn("allowed_extensions", registration)

    def test_firefox_uses_build_path_and_unregistration_checks_manifest(self):
        host = self.local / "local build/aerocast-browser-host.exe"
        host.parent.mkdir()
        host.touch()
        install.main(["firefox", "--host", str(host)], windows=True)
        registration = self.registration("Mozilla")
        self.assertEqual(Path(registration["path"]), host)
        self.assertEqual(registration["allowed_extensions"], ["browser@aerocast.local"])
        self.assertNotIn("allowed_origins", registration)
        self.registry.QueryValueEx.return_value = ("different.json", 1)
        with self.assertRaises(SystemExit):
            install.main(["firefox", "--unregister"], windows=True)
        self.registry.DeleteKeyEx.assert_not_called()
        self.registry.QueryValueEx.return_value = (self.registry.SetValueEx.call_args.args[-1], 1)
        install.main(["firefox", "--unregister"], windows=True)
        self.registry.DeleteKeyEx.assert_called_once()

    def test_rejects_bad_origin_missing_binary_and_shell_wrappers(self):
        script = self.local / "host.cmd"
        script.touch()
        for args in [["chrome", "*"], ["edge", "b" * 32], ["firefox", "--host", str(script)]]:
            with patch.object(sys, "stderr"), self.assertRaises(SystemExit):
                install.main(args, windows=True)
        self.registry.CreateKeyEx.assert_not_called()


@unittest.skipIf(os.name == "nt", "Unix setup only")
class UnixSetup(unittest.TestCase):
    def test_firefox_host_in_private_home_only(self):
        with tempfile.TemporaryDirectory() as home:
            root = Path(home) / ".aerocast-browser"
            args = [sys.executable, install.__file__, "firefox"]
            env = {**os.environ, "HOME": home}
            subprocess.run(args, env=env, capture_output=True, check=True)
            self.assertTrue(os.access(root / "host", os.X_OK))
            self.assertEqual(root.stat().st_mode & 0o077, 0)
            root.chmod(0o755)
            refused = subprocess.run(args, env=env, capture_output=True)
            self.assertNotEqual(refused.returncode, 0)
            self.assertIn(b"owner-only", refused.stderr)
