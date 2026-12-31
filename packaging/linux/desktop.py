"""A private Xvfb desktop has no logind session. Supply only its session state."""

import asyncio
import os
import sys

from dbus_next import PropertyAccess
from dbus_next.aio import MessageBus
from dbus_next.service import ServiceInterface, dbus_property, method


class Manager(ServiceInterface):
    @method()
    def GetSession(self, name: "s") -> "o":
        return "/org/freedesktop/login1/session/ci"


class Session(ServiceInterface):
    @dbus_property(access=PropertyAccess.READ)
    def Id(self) -> "s":
        return "ci"

    @dbus_property(access=PropertyAccess.READ)
    def LockedHint(self) -> "b":
        return False


async def main():
    bus = await MessageBus().connect()
    bus.export("/org/freedesktop/login1", Manager("org.freedesktop.login1.Manager"))
    bus.export("/org/freedesktop/login1/session/ci", Session("org.freedesktop.login1.Session"))
    await bus.request_name("org.freedesktop.login1")
    env = dict(os.environ, DBUS_SYSTEM_BUS_ADDRESS=os.environ["DBUS_SESSION_BUS_ADDRESS"],
               XDG_SESSION_ID="ci", XDG_SESSION_TYPE="x11")
    env.pop("WAYLAND_DISPLAY", None)
    test = await asyncio.create_subprocess_exec(
        sys.executable, "packaging/smoke.py", sys.argv[1], env=env,
    )
    return await test.wait()


sys.exit(asyncio.run(main()))
