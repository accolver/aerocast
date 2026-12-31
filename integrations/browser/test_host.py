import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import time
import unittest


@unittest.skipIf(os.name == "nt", "Unix socket host only")
class FrameRecovery(unittest.TestCase):
    def check_desync(self, frame):
        with tempfile.TemporaryDirectory() as home:
            directory = Path(home) / ".aerocast-browser"
            directory.mkdir(mode=0o700)
            path = directory / "bridge.sock"
            with subprocess.Popen(
                [sys.executable, str(Path(__file__).with_name("host.py"))],
                env={**os.environ, "HOME": home},
                stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            ) as host, socket.socket(socket.AF_UNIX) as client:
                try:
                    for _ in range(200):
                        try:
                            client.connect(str(path))
                            break
                        except (FileNotFoundError, ConnectionRefusedError):
                            time.sleep(0.01)
                    client.settimeout(5)
                    client.sendall(b"{}\n")
                    self.assertEqual(host.stdout.read(6), struct.pack("=I", 2) + b"{}")
                    host.stdin.write(frame)
                    host.stdin.flush()
                    self.assertIn(b"bridge_error", client.recv(1024))
                    host.wait(timeout=1)
                    self.assertFalse(path.exists())
                finally:
                    if host.poll() is None:
                        host.kill()

    def test_undrainable_frame(self):
        self.check_desync(struct.pack("=I", 2**31))

    def test_partial_timeout(self):
        self.check_desync(b"\x02")
