"""Prepare an unpacked extension and register its user-local native host."""
import argparse
import json
import os
from pathlib import Path
import re
import secrets
import shlex
import stat
import sys


def refuse_symlink(path: Path) -> None:
    try:
        info = path.lstat()
    except FileNotFoundError:
        return
    if stat.S_ISLNK(info.st_mode):
        sys.exit(f"Refusing to follow symlink: {path}")


def ensure_dir(path: Path, parents: bool = False) -> None:
    refuse_symlink(path)
    path.mkdir(exist_ok=True, parents=parents)
    info = path.lstat()
    if not stat.S_ISDIR(info.st_mode):
        sys.exit(f"Expected a directory: {path}")


def atomic_write(path: Path, data: bytes, mode: int = 0o600) -> None:
    refuse_symlink(path)
    parent = path.parent
    refuse_symlink(parent)
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    tmp = None
    fd = None
    for _ in range(16):
        candidate = parent / f".{path.name}.{os.getpid()}.{secrets.token_hex(6)}.tmp"
        try:
            fd = os.open(candidate, flags, mode)
            tmp = candidate
            break
        except FileExistsError:
            continue
    if tmp is None or fd is None:
        sys.exit(f"Cannot create temporary file in {parent}")
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(data)
            handle.flush()
        os.chmod(tmp, mode)
        refuse_symlink(path)
        os.replace(tmp, path)
    except BaseException:
        try:
            tmp.unlink()
        except OSError:
            pass
        raise


parser = argparse.ArgumentParser()
parser.add_argument("browser", choices=["chrome", "chromium", "firefox"])
parser.add_argument("extension_id", nargs="?")
args = parser.parse_args()
firefox = args.browser == "firefox"
if args.extension_id and (firefox or not re.fullmatch("[a-p]{32}", args.extension_id)):
    parser.error("Only Chrome/Chromium accept a 32-character extension ID")

os.umask(0o077)
root = Path.home() / ".aerocast-browser"
refuse_symlink(root)
root.mkdir(exist_ok=True)
info = root.lstat()
if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid() or info.st_mode & 0o077:
    sys.exit("Requires an owner-only ~/.aerocast-browser directory")
src = Path(__file__).resolve().parent
extension = root / args.browser
ensure_dir(extension)
for name in ["background.js", "popup.html", "popup.js", "clipboard.html", "clipboard.js"]:
    atomic_write(extension / name, (src / name).read_bytes())
manifest = {
    "manifest_version": 3,
    "name": "AeroCast Browser",
    "version": "1.1",
    "permissions": ["nativeMessaging", "alarms"],
    "optional_permissions": ["tabs", "bookmarks", "history", "clipboardWrite"],
    "incognito": "not_allowed",
    "action": {"default_popup": "popup.html"},
    "background": {"service_worker": "background.js"},
}
addon_id = "browser@aerocast.local"
if firefox:
    manifest["background"] = {"scripts": ["background.js"]}
    manifest["browser_specific_settings"] = {"gecko": {"id": addon_id}}
else:
    manifest["permissions"].append("offscreen")
atomic_write(extension / "manifest.json", json.dumps(manifest, indent=2).encode("utf-8"))
print("Extension:", extension)
if not firefox and not args.extension_id:
    print("Load unpacked, then rerun with its ID as the second argument.")
    sys.exit(0)

host = root / "host"
atomic_write(root / "host.py", (src / "host.py").read_bytes())
atomic_write(
    host,
    ("#!/bin/sh\nexec " + shlex.join([sys.executable, "-I", str(root / "host.py")]) + "\n").encode("utf-8"),
    mode=0o700,
)
if sys.platform == "darwin":
    base = Path.home() / "Library/Application Support"
    folder = {"chrome": "Google/Chrome", "chromium": "Chromium", "firefox": "Mozilla"}[args.browser]
    dest = base / folder / "NativeMessagingHosts"
elif firefox:
    dest = Path.home() / ".mozilla/native-messaging-hosts"
else:
    xdg = os.environ.get("XDG_CONFIG_HOME")
    base = Path(xdg) if xdg and os.path.isabs(xdg) else Path.home() / ".config"
    dest = base / ("chromium" if args.browser == "chromium" else "google-chrome") / "NativeMessagingHosts"
ensure_dir(dest, parents=True)
registration = {
    "name": "local.aerocast.browser",
    "description": "AeroCast Browser",
    "path": str(host),
    "type": "stdio",
}
if firefox:
    registration["allowed_extensions"] = [addon_id]
else:
    registration["allowed_origins"] = [f"chrome-extension://{args.extension_id}/"]
file = dest / "local.aerocast.browser.json"
atomic_write(file, json.dumps(registration, indent=2).encode("utf-8"))
print("Registered:", file)
