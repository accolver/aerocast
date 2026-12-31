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

HOST = "local.aerocast.browser"
EXE = "aerocast-browser-host.exe"
WINDOWS_KEYS = {
    "chrome": r"Google\Chrome",
    "chromium": "Chromium",
    "edge": r"Microsoft\Edge",
    "firefox": "Mozilla",
}


def refuse_symlink(path: Path) -> None:
    try:
        info = path.lstat()
    except FileNotFoundError:
        return
    if stat.S_ISLNK(info.st_mode) or (
        os.name == "nt" and info.st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT
    ):
        sys.exit(f"Refusing to follow a symlink or reparse point: {path}")


def ensure_dir(path: Path, parents: bool = False) -> None:
    refuse_symlink(path)
    path.mkdir(mode=0o700, exist_ok=True, parents=parents)
    info = path.lstat()
    if not stat.S_ISDIR(info.st_mode):
        sys.exit(f"Expected a directory: {path}")


def atomic_write(path: Path, data: bytes, mode: int = 0o600) -> None:
    refuse_symlink(path)
    parent = path.parent
    refuse_symlink(parent)
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0)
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
        if os.name != "nt":
            os.chmod(tmp, mode)
        refuse_symlink(path)
        os.replace(tmp, path)
    except BaseException:
        try:
            tmp.unlink()
        except OSError:
            pass
        raise


def unix_host(browser, root, src):
    host = root / "host"
    atomic_write(root / "host.py", (src / "host.py").read_bytes())
    atomic_write(
        host,
        ("#!/bin/sh\nexec " + shlex.join([sys.executable, "-I", str(root / "host.py")]) + "\n").encode("utf-8"),
        mode=0o700,
    )
    if sys.platform == "darwin":
        base = Path.home() / "Library/Application Support"
        folder = {"chrome": "Google/Chrome", "chromium": "Chromium", "firefox": "Mozilla"}[browser]
        dest = base / folder / "NativeMessagingHosts"
    elif browser == "firefox":
        dest = Path.home() / ".mozilla/native-messaging-hosts"
    else:
        xdg = os.environ.get("XDG_CONFIG_HOME")
        base = Path(xdg) if xdg and os.path.isabs(xdg) else Path.home() / ".config"
        dest = base / ("chromium" if browser == "chromium" else "google-chrome") / "NativeMessagingHosts"
    ensure_dir(dest, parents=True)
    return host, dest / f"{HOST}.json"


def windows_registration(browser, manifest, remove=False):
    import winreg

    key = rf"Software\{WINDOWS_KEYS[browser]}\NativeMessagingHosts\{HOST}"
    # Chromium and Firefox check the 32-bit view first, including on x64.
    view = winreg.KEY_WOW64_32KEY
    user = winreg.HKEY_CURRENT_USER
    if remove:
        with winreg.OpenKey(user, key, 0, winreg.KEY_QUERY_VALUE | view) as handle:
            current, _ = winreg.QueryValueEx(handle, "")
            if Path(current) != manifest:
                sys.exit("Refusing to remove another native host registration")
        winreg.DeleteKeyEx(user, key, view)
        print("Unregistered:", key)
    else:
        with winreg.CreateKeyEx(user, key, 0, winreg.KEY_SET_VALUE | view) as handle:
            winreg.SetValueEx(handle, "", 0, winreg.REG_SZ, str(manifest))
        print("Registry:", rf"HKCU\{key}")


def main(argv=None, windows=os.name == "nt"):
    parser = argparse.ArgumentParser()
    parser.add_argument("browser", choices=list(WINDOWS_KEYS) if windows else ["chrome", "chromium", "firefox"])
    parser.add_argument("extension_id", nargs="?")
    if windows:
        parser.add_argument("--host", type=Path, help=f"Path to the installed or locally built {EXE}")
        parser.add_argument("--unregister", action="store_true", help="Remove the current user's registration")
    args = parser.parse_args(argv)
    firefox = args.browser == "firefox"
    if args.extension_id is not None and (firefox or not re.fullmatch("[a-p]{32}", args.extension_id)):
        parser.error("Only Chromium-based browsers accept a 32-character extension ID")

    if windows:
        local = Path(os.environ.get("LOCALAPPDATA", ""))
        if not local.is_absolute() or local.drive.startswith("\\\\"):
            sys.exit("Requires a local Windows app data directory")
        root = local / "AeroCastBrowser"
        file = root / f"{HOST}.{args.browser}.json"
        if args.unregister:
            if args.host or args.extension_id:
                parser.error("--unregister takes only the browser name")
            windows_registration(args.browser, file, remove=True)
            return
        # Python 3.13+ applies a private Windows ACL when creating mode 0700.
        if sys.version_info < (3, 13):
            sys.exit("Windows setup requires Python 3.13 or newer")
        if firefox or args.extension_id:
            host = args.host or local / "Programs" / "AeroCast" / EXE
            if host.drive.startswith("\\\\"):
                sys.exit("A local host executable is required")
            refuse_symlink(host)
            host = host.resolve()
            if host.drive.startswith("\\\\") or host.name.lower() != EXE or not host.is_file():
                sys.exit(f"Specify --host with a local path to {EXE}")
        ensure_dir(root)
    else:
        os.umask(0o077)
        root = Path.home() / ".aerocast-browser"
        ensure_dir(root)
        info = root.lstat()
        if info.st_uid != os.geteuid() or info.st_mode & 0o077:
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
        return

    if not windows:
        host, file = unix_host(args.browser, root, src)
    registration = {
        "name": HOST,
        "description": "AeroCast Browser",
        "path": str(host),
        "type": "stdio",
    }
    if firefox:
        registration["allowed_extensions"] = [addon_id]
    else:
        registration["allowed_origins"] = [f"chrome-extension://{args.extension_id}/"]
    atomic_write(file, json.dumps(registration, indent=2).encode("utf-8"))
    if windows:
        windows_registration(args.browser, file)
    print("Registered:", file)


if __name__ == "__main__":
    main()
