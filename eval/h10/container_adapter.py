"""Offline Docker bridge. No network, credentials, host code mounts or live provider."""
import json
import os
import re
import selectors
import subprocess
import time
import uuid

from scripts import ANSWERS, SOLUTIONS


def image_id(value):
    return bool(re.fullmatch(r"sha256:[0-9a-f]{64}", value))


def docker_run(root, image, command, readonly=False, name=None):
    if not image_id(image) or "," in str(root):
        raise ValueError("pinned image ID and mount path without commas required")
    mount = f"type=bind,source={root},target=/workspace" + (",readonly" if readonly else "")
    return ["docker", "run", "--rm", "--name", name or "h10-" + uuid.uuid4().hex,
            "--pull", "never", "--network", "none", "--read-only", "--cap-drop", "ALL",
            "--security-opt", "no-new-privileges", "--pids-limit", "64", "--memory", "512m",
            "--cpus", "1", "--user", f"{os.getuid()}:{os.getgid()}", "--env", "HOME=/tmp",
            "--tmpfs", "/tmp:rw,nosuid,nodev,size=64m",
            "--mount", mount, "--workdir", "/workspace", "--entrypoint", command[0],
            "-i", image, *command[1:]]


def cleanup(name):
    try:
        for attempt in range(4):
            result = subprocess.run(["docker", "rm", "-f", name], stdout=subprocess.DEVNULL,
                                    stderr=subprocess.PIPE, timeout=15, check=False)
            if result.returncode == 0:
                return
            if b"No such container" in result.stderr and attempt >= 2:
                return
            time.sleep(.25)
        raise RuntimeError(f"Container cleanup failed: {name}: {result.stderr[:300]!r}")
    except (OSError, subprocess.TimeoutExpired) as e:
        raise RuntimeError(f"Container cleanup could not be verified: {name}") from e


def grade_command(root, image, command, timeout, marker):
    name = "h10-" + uuid.uuid4().hex
    try:
        from grade_process import completed_with_marker
        return completed_with_marker(docker_run(root, image, command, readonly=True, name=name),
                                     marker, timeout)
    finally:
        cleanup(name)


def run_adapter(task, root, image, meter, trace, Stop, scenario=None, harness=None):
    name = "h10-" + uuid.uuid4().hex
    command = docker_run(root, image, ["/h10-adapter"], name=name)
    start = time.monotonic()
    deadline = start + meter.limits.seconds
    proc = None
    selector = selectors.DefaultSelector()
    initial = dict(type="task", prompt=task["prompt"])
    if scenario:
        initial.update(harness=harness, primary="answer.json" if task["id"] in ANSWERS else "app.py")
    pending = bytearray((json.dumps(initial) + "\n").encode())
    incoming = bytearray()
    requests = 0
    turns_used = 0

    def event(kind, **fields):
        if len(trace) >= 4096:
            raise Stop("adapter_protocol")
        trace.append(dict(event=kind, elapsed_ms=round((time.monotonic() - start) * 1000, 3), **fields))

    try:
        proc = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, bufsize=0)
        os.set_blocking(proc.stdout.fileno(), False)
        os.set_blocking(proc.stdin.fileno(), False)
        selector.register(proc.stdout, selectors.EVENT_READ)
        selector.register(proc.stdin, selectors.EVENT_WRITE)
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise Stop("timeout")
            for key, _ in selector.select(min(remaining, 1)):
                if key.fileobj is proc.stdin:
                    try:
                        n = os.write(proc.stdin.fileno(), pending)
                    except BrokenPipeError:
                        raise Stop("adapter_protocol")
                    del pending[:n]
                    if not pending:
                        selector.unregister(proc.stdin)
                    continue
                chunk = os.read(proc.stdout.fileno(), 8192)
                if not chunk:
                    raise Stop("adapter_protocol")
                incoming.extend(chunk)
                if len(incoming) > 65536:
                    raise Stop("adapter_protocol")
                while b"\n" in incoming:
                    line, _, rest = incoming.partition(b"\n")
                    incoming = bytearray(rest)
                    try:
                        message = json.loads(line)
                        kind = message["type"]
                    except (ValueError, KeyError, TypeError):
                        raise Stop("adapter_protocol")
                    if kind == "request":
                        if pending or not isinstance(message.get("retry", False), bool):
                            raise Stop("adapter_protocol")
                        retry = message.get("retry", False)
                        if message.get("protocol") == 2:
                            from trajectories import turns
                            if not scenario:
                                raise Stop("adapter_protocol")
                            wire = message.get("wire_tokens")
                            auxiliary = message.get("auxiliary", False)
                            if (type(wire) is not int or wire < 0 or type(message.get("scope")) is not bool
                                    or type(auxiliary) is not bool):
                                raise Stop("adapter_protocol")
                            event("request", input_tokens=0, output_tokens=0, retry=retry, charged=False,
                                  serialized_tokens=wire, tokenizer="cl100k_base", auxiliary=auxiliary,
                                  nudge=message.get("nudge") if message.get("nudge") in
                                  ("workspace", "verification", "tasks", "none") else "unknown")
                            meter.charge(100, 40, retry)
                            trace[-1].update(input_tokens=100, output_tokens=40, charged=True)
                            if auxiliary:
                                calls = []
                            elif harness == "aider":
                                from trajectories import aider_reply
                                reply = aider_reply(task, scenario, turns_used)
                                if reply == "interrupt":
                                    raise Stop("interrupted")
                                calls = []
                            else:
                                steps = turns(task, scenario, message["scope"])
                                turn = steps[min(turns_used, len(steps) - 1)]
                                if turn == "interrupt":
                                    raise Stop("interrupted")
                                calls = turn if isinstance(turn, list) else []
                            if not auxiliary:
                                turns_used += 1
                        elif requests == 0:
                            meter.charge(100, 40, retry)
                            event("request", input_tokens=100, output_tokens=40, retry=retry)
                            calls = [{"name": "read_file", "arguments": {"path": "app.py"}}]
                        elif requests == 1:
                            meter.charge(100, 40, retry)
                            event("request", input_tokens=100, output_tokens=40, retry=retry)
                            if task["id"] in ANSWERS:
                                path, content = "answer.json", json.dumps(ANSWERS[task["id"]])
                            else:
                                path, content = "app.py", SOLUTIONS[task["id"]]
                            calls = [{"name": "write_file", "arguments": {"path": path, "content": content}}]
                        else:
                            meter.charge(100, 40, retry)
                            event("request", input_tokens=100, output_tokens=40, retry=retry)
                            calls = []
                        requests += 1
                        response_text = reply if harness == "aider" and message.get("protocol") == 2 else (
                            "done" if not calls else None)
                        pending.extend((json.dumps(dict(type="response", tool_calls=calls,
                                                        text=response_text)) + "\n").encode())
                        selector.register(proc.stdin, selectors.EVENT_WRITE)
                    elif kind == "tool":
                        if not isinstance(message.get("ok"), bool):
                            raise Stop("adapter_protocol")
                        # Adapter supplied telemetry; names and content are never copied to traces.
                        tool = message.get("name", "adapter")
                        operation = message.get("operation")
                        event("tool", name=tool if isinstance(tool, str) and re.fullmatch(r"[\w-]{1,40}", tool) else "adapter",
                              ok=message["ok"], verification=message.get("verification") is True,
                              operation=operation if operation in ("read", "write", "shell", "scope", "malformed") else None)
                    elif kind == "verification":
                        if type(message.get("ok")) is not bool:
                            raise Stop("adapter_protocol")
                        event("verification", ok=message["ok"])
                    elif kind == "complete":
                        if not requests or pending:
                            raise Stop("adapter_protocol")
                        if "exit_code" in message:
                            if type(message["exit_code"]) is not int or type(message.get("declared")) is not bool:
                                raise Stop("adapter_protocol")
                            event("harness_result", exit_code=message["exit_code"], declared=message["declared"],
                                  verified=message.get("verified") is True)
                        event("complete")
                        return
                    else:
                        raise Stop("adapter_protocol")
    except OSError:
        raise Stop("adapter_error")
    finally:
        selector.close()
        if proc:
            proc.kill()
            proc.wait()
            proc.stdin.close()
            proc.stdout.close()
            cleanup(name)
