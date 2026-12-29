"""A single native-messaging port, accessible only inside a private user directory."""
import fcntl
import json
import os
from pathlib import Path
import select
import socket
import stat
import struct
import sys
import time

MAX_REQUEST_BYTES = 8192
MAX_FRAME_BYTES = 256 * 1024
MAX_DRAIN_BYTES = 16 * 1024 * 1024


class DrainedFrameError(ValueError):
    """The rejected frame was completely consumed; the next header is aligned."""


def read_frame():
    deadline = time.monotonic() + 3.0

    def read_exact(size):
        data = bytearray()
        while len(data) < size:
            left = deadline - time.monotonic()
            if left <= 0 or not select.select([0], [], [], left)[0]:
                raise TimeoutError("native host read timeout")
            part = os.read(0, size - len(data))
            if not part:
                raise EOFError
            data.extend(part)
        return bytes(data)

    size, = struct.unpack("=I", read_exact(4))
    if size > MAX_FRAME_BYTES:
        if size <= MAX_DRAIN_BYTES:
            remaining = size
            while remaining > 0:
                left = deadline - time.monotonic()
                if left <= 0 or not select.select([0], [], [], left)[0]:
                    raise TimeoutError("native host drain timeout")
                part = os.read(0, min(65536, remaining))
                if not part:
                    raise EOFError
                remaining -= len(part)
            raise DrainedFrameError("native host frame too large")
        raise ValueError("native host frame too large")
    return read_exact(size)


def read_client_request(client, max_bytes=MAX_REQUEST_BYTES, timeout=1.0):
    deadline = time.monotonic() + timeout
    data = bytearray()
    while len(data) <= max_bytes:
        left = deadline - time.monotonic()
        if left <= 0:
            raise TimeoutError("client read timeout")
        client.settimeout(left)
        chunk = client.recv(min(4096, max_bytes + 1 - len(data)))
        if not chunk:
            break
        nl = chunk.find(b"\n")
        if nl != -1:
            data.extend(chunk[: nl + 1])
            if len(data) > max_bytes:
                raise ValueError("request too large")
            return bytes(data)
        data.extend(chunk)
    raise ValueError("request too large or missing newline")


def send_error(client, message):
    try:
        payload = json.dumps({"ok": False, "error": message}, separators=(",", ":")).encode("utf-8")
        client.sendall(payload)
    except OSError:
        pass


def serve():
    os.umask(0o077)
    directory = Path.home() / ".aerocast-browser"
    info = directory.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid() or info.st_mode & 0o077:
        raise PermissionError
    path = directory / "bridge.sock"
    with (directory / "lock").open("a") as lock, socket.socket(socket.AF_UNIX) as server:
        # Never replace another running browser/profile.
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        path.unlink(missing_ok=True)
        server.bind(str(path))
        server.listen(4)
        try:
            while True:
                readable, _, _ = select.select([0, server], [], [])
                if 0 in readable:
                    try:
                        # Drain any late/unsolicited frame; exit only on stdin EOF.
                        read_frame()
                    except DrainedFrameError:
                        pass
                    except (EOFError, TimeoutError, ValueError):
                        break
                    continue
                if server not in readable:
                    continue
                client, _ = server.accept()
                with client:
                    try:
                        raw = read_client_request(client)
                    except TimeoutError:
                        send_error(client, "timeout")
                        continue
                    except (OSError, ValueError):
                        send_error(client, "invalid_request")
                        continue
                    try:
                        parsed = json.loads(raw.decode("utf-8"))
                    except (UnicodeDecodeError, json.JSONDecodeError):
                        send_error(client, "invalid_json")
                        continue
                    if not isinstance(parsed, dict):
                        send_error(client, "invalid_request")
                        continue
                    payload = json.dumps(parsed, separators=(",", ":")).encode("utf-8")
                    if len(payload) > MAX_REQUEST_BYTES:
                        send_error(client, "request_too_large")
                        continue
                    try:
                        sys.stdout.buffer.write(struct.pack("=I", len(payload)) + payload)
                        sys.stdout.buffer.flush()
                    except OSError:
                        break
                    # Drain even cancelled searches so responses cannot cross clients.
                    try:
                        reply = read_frame()
                    except EOFError:
                        break
                    except DrainedFrameError:
                        send_error(client, "bridge_error")
                        continue
                    except (TimeoutError, ValueError):
                        # Without request IDs even a late, complete response
                        # could otherwise reach the next socket client.
                        send_error(client, "bridge_error")
                        break
                    try:
                        client.sendall(reply)
                    except OSError:
                        pass
        finally:
            path.unlink(missing_ok=True)


if __name__ == "__main__":
    try:
        serve()
    except (EOFError, OSError, ValueError):
        sys.exit(1)
