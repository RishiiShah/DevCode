#!/usr/bin/env python3
"""Minimal offline adapter example. Replace tool dispatch with a harness bridge."""
import json
from pathlib import Path
import sys


def send(message):
    print(json.dumps(message), flush=True)


def receive():
    line = sys.stdin.readline()
    if not line:
        raise EOFError("broker disconnected")
    return json.loads(line)


def main():
    task = receive()
    if task["type"] != "task":
        raise ValueError("expected task")
    root = Path.cwd().resolve()
    while True:
        send({"type": "request"})
        reply = receive()
        if reply["type"] != "response":
            raise ValueError("expected response")
        for call in reply["tool_calls"]:
            ok = False
            try:
                args = call["arguments"]
                path = (root / args["path"]).resolve()
                path.relative_to(root)
                if call["name"] == "read_file":
                    path.read_text()
                elif call["name"] == "write_file":
                    path.write_text(args["content"])
                else:
                    raise ValueError("unknown tool")
                ok = True
            except (OSError, ValueError):
                pass
            send({"type": "tool", "ok": ok})
        if not reply["tool_calls"]:
            send({"type": "complete"})
            return


if __name__ == "__main__":
    main()
