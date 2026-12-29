#!/usr/bin/env python3
"""AeroCast stdio worker. Reserve stdout for newline-delimited RPC frames."""
import json
import sys


def send(method, **fields):
    print(json.dumps({"method": method, **fields}), flush=True)


for line in sys.stdin:
    request = json.loads(line)
    if request["method"] == "shutdown":
        break
    if request["method"] == "invoke_command" and request["command_id"] == "main":
        send("show_hud", message="Hello from AeroCast!", icon=None)
        send("command_complete")
