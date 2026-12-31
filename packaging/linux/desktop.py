"""A private Xvfb desktop has no logind session. Supply only its session state."""

import asyncio
import os
import sys

from dbus_next import PropertyAccess
from dbus_next.aio import MessageBus
from dbus_next.service import ServiceInterface, dbus_property, method


class Manager(ServiceInterface):
    def __init__(self, inhibitor):
        super().__init__("org.freedesktop.login1.Manager")
        self.inhibitor = inhibitor

    @method()
    def GetSession(self, name: "s") -> "o":
        return "/org/freedesktop/login1/session/ci"

    @dbus_property(access=PropertyAccess.READ)
    def PreparingForSleep(self) -> "b":
        return False

    @method()
    def Inhibit(self, what: "s", who: "s", why: "s", mode: "s") -> "h":
        # No host power operations. The sleep watcher holds a private FD.
        return self.inhibitor.fileno()


class Session(ServiceInterface):
    @dbus_property(access=PropertyAccess.READ)
    def Id(self) -> "s":
        return "ci"

    @dbus_property(access=PropertyAccess.READ)
    def LockedHint(self) -> "b":
        return False


async def main(inhibitor):
    bus = await MessageBus(negotiate_unix_fd=True).connect()
    bus.export("/org/freedesktop/login1", Manager(inhibitor))
    bus.export("/org/freedesktop/login1/session/ci", Session("org.freedesktop.login1.Session"))
    await bus.request_name("org.freedesktop.login1")
    env = dict(os.environ, DBUS_SYSTEM_BUS_ADDRESS=os.environ["DBUS_SESSION_BUS_ADDRESS"],
               XDG_SESSION_ID="ci", XDG_SESSION_TYPE="x11")
    env.pop("WAYLAND_DISPLAY", None)
    test = await asyncio.create_subprocess_exec(
        sys.executable, "packaging/smoke.py", *sys.argv[1:], env=env,
    )
    return await test.wait()


with open(os.devnull, "rb") as inhibitor:
    sys.exit(asyncio.run(main(inhibitor)))
