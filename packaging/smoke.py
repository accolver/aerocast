"""Run the real desktop daemon and CLI on a disposable desktop account."""

import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time


def windows_popup_visible(pid):
    """Check native visibility, independently of what the daemon reports."""
    import ctypes as c
    from ctypes import wintypes as w

    user = c.WinDLL("user32", use_last_error=True)
    callback = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    user.EnumWindows.argtypes = [callback, w.LPARAM]
    user.GetWindowThreadProcessId.argtypes = [w.HWND, c.POINTER(w.DWORD)]
    user.IsWindowVisible.argtypes = [w.HWND]
    user.GetWindowRect.argtypes = [w.HWND, c.POINTER(w.RECT)]
    found = False

    @callback
    def visit(hwnd, unused):
        nonlocal found
        owner = w.DWORD()
        rect = w.RECT()
        if (user.GetWindowThreadProcessId(hwnd, c.byref(owner)) and owner.value == pid
                and user.IsWindowVisible(hwnd) and user.GetWindowRect(hwnd, c.byref(rect))
                and rect.right - rect.left >= 100 and rect.bottom - rect.top >= 60):
            found = True
        return True

    if not user.EnumWindows(visit, 0):
        raise c.WinError(c.get_last_error())
    return found


def smoke(directory, home):
    suffix = ".exe" if os.name == "nt" else ""
    cli = directory / ("aerocast" + suffix)
    daemon = directory / ("aerocast-daemon" + suffix)
    config = home / "config.toml"
    config.write_text("[general]\ndismiss-on-blur = false\n")
    measure = sys.argv[2:] == ["--measure-paint"]
    if measure and (sys.platform != "linux" or os.environ.get("XDG_SESSION_ID") != "ci"):
        raise RuntimeError("Use packaging/linux/desktop.py with xvfb-run for paint measurements")
    logging = "info,aerocast_latency=trace" if measure else "info"
    env = dict(os.environ, AEROCAST_CONFIG=str(config), RUST_LOG=logging)
    if os.name == "nt":
        env["AEROCAST_SOCKET"] = rf"\\.\pipe\aerocast-smoke-{os.getpid()}"
    else:
        env.update(HOME=str(home), AEROCAST_SOCKET=str(home / "s.sock"))
    if measure:
        data = home / "data"
        applications = data / "applications"
        applications.mkdir(parents=True)
        for n in range(10_000):
            title = "Search Tool" if n % 10 else "Éditeur"
            (applications / f"fixture-{n}.desktop").write_text(
                f"[Desktop Entry]\nType=Application\nName={title} {n}\nExec=/bin/true\n",
                encoding="utf-8",
            )
        env["XDG_DATA_HOME"] = str(data)

    def run(*args, check=True):
        return subprocess.run([cli, *args], env=env, capture_output=True,
                              encoding="utf-8", timeout=10, check=check)

    version = run("--version").stdout.strip().split()[-1]
    if os.environ.get("VERSION", version) != version:
        raise RuntimeError(f"Unexpected installed version: {version}")

    with tempfile.TemporaryFile() as logs:
        process = subprocess.Popen([daemon, "--hidden"], env=env, stdout=logs,
                                   stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 60
            while process.poll() is None:
                result = run("status", "--json", check=False)
                if result.returncode == 0:
                    break
                if time.monotonic() > deadline:
                    raise RuntimeError(result.stderr)
                time.sleep(0.25)
            else:
                raise RuntimeError(f"Daemon exited during startup ({process.returncode})")
            status = json.loads(result.stdout)
            if status["visible"] or status["version"] != version:
                raise RuntimeError(status)
            doctor = run("doctor")
            if measure and json.loads(doctor.stdout)["apps_discovered"] < 10_000:
                raise RuntimeError("The 10k search fixture was not indexed")
            for command, visible in [("show", True), ("hide", False),
                                     ("toggle", True), ("toggle", False)]:
                run(command)
                # Let the native event loop open/close the window before checking.
                time.sleep(1)
                status = json.loads(run("status", "--json").stdout)
                if process.poll() is not None or status["visible"] != visible:
                    raise RuntimeError(f"After {command}: {status}")
                if os.name == "nt":
                    deadline = time.monotonic() + 15
                    while windows_popup_visible(process.pid) != visible:
                        if process.poll() is not None or time.monotonic() > deadline:
                            raise RuntimeError(f"Windows popup visibility mismatch after {command}")
                        time.sleep(0.25)
                if visible and sys.platform == "linux" and not env.get("WAYLAND_DISPLAY"):
                    deadline = time.monotonic() + 15
                    while True:
                        tree = subprocess.check_output(["xwininfo", "-root", "-tree"], timeout=5)
                        if b"io.aerocast.AeroCast" in tree:
                            break
                        if process.poll() is not None or time.monotonic() > deadline:
                            raise RuntimeError(f"No native AeroCast X11 window: {tree!r}")
                        time.sleep(0.25)
                    if measure and command == "show":
                        # Run only on a disposable Xvfb display. Keep keystrokes
                        # separate so coalesced frames don't dominate the sample.
                        window = next(line.split()[0] for line in tree.splitlines()
                                      if b"io.aerocast.AeroCast" in line)
                        subprocess.run(["xdotool", "windowfocus", window], timeout=5, check=True)
                        keys = ["s", "e", "a", "BackSpace", "BackSpace", "BackSpace"]
                        subprocess.run(["xdotool", "key", "--delay", "80", *(keys * 40)],
                                       timeout=45, check=True)
            if os.name == "nt":
                # Launching a second copy should focus the first and exit.
                subprocess.run([daemon], env=env, timeout=20, check=True)
                if not json.loads(run("status", "--json").stdout)["visible"]:
                    raise RuntimeError("Second launch did not reach the resident daemon")
        except subprocess.CalledProcessError as error:
            print(error.stderr, file=sys.stderr)
            raise
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
            logs.seek(0)
            trace = logs.read().decode(errors="replace")
            print("\n".join(line for line in trace.splitlines() if "search edit to paint:" not in line))
        if "panicked at" in trace:
            raise RuntimeError("Daemon panic")
        failures = [line for line in trace.splitlines() if "failed to open AeroCast overlay window" in line]
        if failures and sys.platform == "darwin" and env.get("RUNNER_ENVIRONMENT") == "github-hosted" \
                and all("accessing a compatible Metal device" in line for line in failures):
            print("::warning::Hosted Mac has no Metal device; verify rendering on hardware")
        elif failures:
            raise RuntimeError("Desktop rendering failed")
        if measure:
            samples = sorted(int(n) for n in re.findall(r"search edit to paint: (\d+) us", trace))
            if len(samples) < 100:
                raise RuntimeError(f"Only {len(samples)} acknowledged query paints; expected at least 100")
            p95 = samples[len(samples) * 95 // 100]
            print(f"Search edit to GPUI paint ({len(samples)} samples, µs): "
                  f"median {samples[len(samples) // 2]}, p95 {p95}, "
                  f"p99 {samples[len(samples) * 99 // 100]}")
            budget = os.environ.get("CAST_PAINT_P95_US")
            if budget and p95 > int(budget):
                raise RuntimeError(f"Search paint p95 {p95} µs exceeds {budget} µs")
    print(f"AeroCast {version}: desktop IPC, diagnostics and visibility passed")


# Keep AF_UNIX paths below Darwin's 104-byte limit, including the NUL.
with tempfile.TemporaryDirectory(dir="/tmp" if sys.platform == "darwin" else None) as tmp:
    smoke(Path(sys.argv[1]).resolve(), Path(tmp))
