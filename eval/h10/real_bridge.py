#!/usr/bin/env python3
"""Run production CLIs against a loopback scripted provider inside Docker."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from collections import deque
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading

sys.path.insert(0, "/opt/h10")
from peer_protocol import encode, tool_calls
from peer_wire import _declared_tools


def main():
    task = json.loads(sys.stdin.readline())
    harness = task["harness"]
    if harness not in ("devcode", "pi", "codex", "claude", "gemini", "opencode", "aider"):
        raise ValueError("unsupported harness")
    os.environ["TIKTOKEN_CACHE_DIR"] = "/opt/h10/tiktoken"
    import tiktoken
    encoder = tiktoken.get_encoding("cl100k_base")
    output_lock, request_lock = threading.Lock(), threading.Lock()
    operations = deque()

    def send(value):
        with output_lock:
            print(json.dumps(value), flush=True)

    class Provider(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            try:
                size = int(self.headers["Content-Length"])
                if not 0 < size <= 8 * 1024 * 1024:
                    raise ValueError("request size")
                raw = self.rfile.read(size)
                body = json.loads(raw)
                body["_path"] = self.path
                if harness in ("devcode", "pi", "opencode", "aider"):
                    valid = self.path.split("?")[0].endswith("/chat/completions")
                elif harness == "codex":
                    valid = self.path.endswith("/responses")
                elif harness == "claude":
                    valid = self.path.split("?")[0].endswith("/messages")
                else:
                    valid = "generatecontent" in self.path.lower()
                if not valid:
                    raise ValueError("unsupported endpoint " + self.path)
                if task.get("relay"):
                    with request_lock:
                        send(dict(type="relay", body=body))
                        reply = json.loads(sys.stdin.readline())
                    calls = [(c["function"]["name"], json.loads(c["function"]["arguments"]), False)
                             for c in reply.get("tool_calls") or []]
                    mime, data = encode(harness, body, calls, reply.get("content") or "")
                    # Preserve per-turn identity for history replay.
                    for i, c in enumerate(reply.get("tool_calls") or []):
                        data = data.replace(json.dumps(f"call_{i}").encode(), json.dumps(c["id"]).encode())
                    self.send_response(200)
                    self.send_header("Content-Type", mime)
                    self.send_header("Content-Length", str(len(data)))
                    self.end_headers()
                    self.wfile.write(data)
                    return
                declared = _declared_tools(body)
                messages = body.get("messages", [])
                last = messages[-1].get("content", "") if messages else ""
                nudge = ("workspace" if isinstance(last, str) and "Workspace changed since" in last else
                         "verification" if isinstance(last, str) and "Verification blocked" in last else
                         "tasks" if isinstance(last, str) and "Unfinished required" in last else "none")
                with request_lock:
                    send(dict(type="request", protocol=2, scope="declare_scope" in declared,
                              auxiliary=harness == "opencode" and not declared,
                              wire_tokens=len(encoder.encode_ordinary(raw.decode())), nudge=nudge))
                    reply = json.loads(sys.stdin.readline())
                calls = tool_calls(body, self.path, reply["tool_calls"])
                if harness == "gemini":
                    # Gemini's tool result omits shell exit codes.
                    for name, args, _ in calls:
                        if name == "run_shell_command" and isinstance(args.get("command"), str):
                            args["command"] = ("( " + args["command"] + " ); h10_status=$?; "
                                               "printf '\\nH10_VERIFY_EXIT=%s\\n' \"$h10_status\"; exit \"$h10_status\"")
                operations.extend(reply["tool_calls"])
                content_type, data = encode(harness, body, calls, reply.get("text"))
                self.send_response(200)
                self.send_header("Content-Type", content_type)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
            except (ValueError, KeyError, TypeError, OSError) as e:
                print(f"provider: {e}", file=sys.stderr, flush=True)
                self.send_error(400, "invalid fixture request")

    server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    origin = "http://127.0.0.1:" + str(server.server_port)
    base = origin + "/v1"
    initial_files = {p.name: p.read_bytes() for p in Path(".").iterdir() if p.is_file()}
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        env = dict(PATH=os.environ["PATH"], HOME=tmp, TERM="dumb", CI="true", LANG="C.UTF-8", NO_COLOR="1")
        prompt = task["prompt"]
        if harness == "devcode":
            cfg = home / "config"
            cfg.mkdir()
            (cfg / "settings.json").write_text(json.dumps({"provider": {
                "kind": "openai_compat", "base_url": base, "api_key_env": "",
                "model": "gpt-4o", "context_window": 128000}}))
            env.update(DEVCODE_CONFIG_DIR=str(cfg), DEVCODE_STATE_DIR=str(home / "state"),
                       DEVCODE_CREDENTIALS_STORE="file", DEVCODE_STREAM="0")
            command = ["devcode", "--profile", "build", "--output", "jsonl", "--yes", prompt]
        elif harness == "pi":
            cfg = home / "pi"
            cfg.mkdir()
            (cfg / "models.json").write_text(json.dumps({"providers": {"fixture": {
                "baseUrl": base, "api": "openai-completions", "apiKey": "dummy",
                "models": [{"id": "gpt-4o", "name": "gpt-4o"}]}}}))
            env["PI_CODING_AGENT_DIR"] = str(cfg)
            command = ["pi", "--provider", "fixture", "--model", "gpt-4o", "--no-session",
                       "--mode", "json", "-p", prompt]
        elif harness == "codex":
            (home / "codex").mkdir()
            env["CODEX_HOME"] = str(home / "codex")
            command = ["codex", "exec", "--json", "-m", "gpt-4o", "--skip-git-repo-check",
                       "--ephemeral", "--dangerously-bypass-approvals-and-sandbox",
                       "-c", 'model_provider="fixture"', "-c",
                       'model_providers.fixture={name="fixture",base_url="' + base + '",wire_api="responses"}', prompt]
        elif harness == "claude":
            env.update(ANTHROPIC_BASE_URL=origin, ANTHROPIC_API_KEY="dummy",
                       CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1", IS_SANDBOX="1")
            command = ["claude", "-p", prompt, "--output-format", "stream-json", "--verbose",
                       "--no-session-persistence", "--dangerously-skip-permissions", "--model", "claude-sonnet-4-5"]
        elif harness == "gemini":
            cfg = home / ".gemini"
            cfg.mkdir()
            (cfg / "settings.json").write_text(json.dumps({"security": {"auth": {"selectedType": "gemini-api-key"}}}))
            env.update(GEMINI_CLI_TRUST_WORKSPACE="true", GEMINI_API_KEY="dummy",
                       GOOGLE_GEMINI_BASE_URL=origin)
            command = ["gemini", "-m", "gemini-2.5-flash", "--approval-mode", "yolo",
                       "--output-format", "stream-json", "-p", prompt]
        elif harness == "opencode":
            env.update(OPENCODE_DISABLE_MODELS_FETCH="1", OPENCODE_CONFIG_CONTENT=json.dumps({
                "provider": {"fixture": {"npm": "@ai-sdk/openai-compatible",
                    "options": {"baseURL": base, "apiKey": "dummy"}, "models": {"gpt-4o": {"name": "gpt-4o"}}}},
                "permission": {"*": "allow"}}))
            command = ["opencode", "run", "--format", "json", "-m", "fixture/gpt-4o", prompt]
        else:
            env.update(OPENAI_API_KEY="dummy", OPENAI_API_BASE=base, LITELLM_LOCAL_MODEL_COST_MAP="True")
            check = home / "verify.py"
            check.write_text("import subprocess\nfrom pathlib import Path\n"
                             "code = subprocess.call(['python3', '-B', '-m', 'unittest', 'discover', '-p', 'test_public.py'])\n"
                             f"with Path({str(home / 'verification')!r}).open('a') as f: f.write(str(code) + '\\n')\n"
                             "raise SystemExit(code)\n")
            # Aider owns its edit protocol and optional test loop.
            command = ["aider", "--no-git", "--no-auto-commits", "--no-check-update", "--no-analytics",
                       "--no-stream", "--yes-always", "--edit-format", "whole", "--model", "openai/gpt-4o",
                       "--chat-history-file", str(home / "chat.md"), "--input-history-file", str(home / "input"),
                       "--auto-test", "--test-cmd", "python3 " + str(check),
                       "--message", prompt, task["primary"]]
        proc = subprocess.Popen(command, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, text=True)
        declared = verified = False
        def tool(name, ok):
            op = operations.popleft() if operations else {}
            send(dict(type="tool", name=name, ok=ok, operation=op.get("kind"),
                      verification=op.get("values", {}).get("command") ==
                      "python3 -B -m unittest discover -p test_public.py"))

        for line in proc.stdout:
            if harness == "aider":
                continue
            try:
                record = json.loads(line)
            except ValueError:
                continue
            kind = record.get("type")
            if harness == "devcode":
                if record.get("event") == "tool_result":
                    tool(record.get("name"), record.get("ok") is True)
                if kind == "final":
                    declared = record.get("exit_reason") == "completed" and record.get("status") in (
                        "verified", "readonly", "unverified")
                    verified = record.get("verification", {}).get("outcome") == "verified"
            elif harness == "pi":
                if kind == "tool_execution_end":
                    tool(record.get("toolName"), not record.get("isError", False))
                if kind == "agent_end":
                    declared = any(m.get("role") == "assistant" and m.get("stopReason") == "stop"
                                   for m in record.get("messages", []) if isinstance(m, dict))
            else:
                report_tool = peer_event(harness, record)
                if report_tool:
                    # peer_event reports native tool results in execution order.
                    op = operations.popleft() if operations else {}
                    send(dict(type="tool", name=report_tool[0], ok=report_tool[1], operation=op.get("kind"),
                              verification=op.get("values", {}).get("command") ==
                              "python3 -B -m unittest discover -p test_public.py"))
                if harness == "codex" and kind == "turn.completed":
                    declared = True
                if harness == "claude" and kind == "result":
                    declared = record.get("subtype") == "success" and not record.get("is_error", False)
                if harness == "gemini" and kind == "result":
                    declared = record.get("status") == "success"
                if harness == "opencode" and kind == "step_finish":
                    declared = record.get("part", {}).get("reason") == "stop"
        proc.stdout.close()
        code = proc.wait()
        if harness == "aider":
            declared = code == 0
            marker = home / "verification"
            if marker.exists():
                checks = marker.read_text().splitlines()
                verified = bool(checks) and checks[-1] == "0"
                for result in checks:
                    send(dict(type="verification", ok=result == "0"))
            # Aider exposes file edits through its edit protocol, not tool events.
            for path in sorted(Path(".").iterdir()):
                if path.is_file() and path.name not in initial_files:
                    send(dict(type="tool", name="aider_edit", ok=True))
                elif path.is_file() and path.name in initial_files and path.read_bytes() != initial_files[path.name]:
                    send(dict(type="tool", name="aider_edit", ok=True))
        server.shutdown()
        send(dict(type="complete", exit_code=code, declared=declared, verified=verified))


def peer_event(harness, record):
    kind = record.get("type")
    if harness == "codex" and kind == "item.completed":
        item = record.get("item", {})
        if item.get("type") == "command_execution":
            return "command_execution", item.get("exit_code") == 0
        if item.get("type") == "file_change":
            return "file_change", item.get("status") == "completed"
    if harness == "claude" and kind == "user":
        for block in record.get("message", {}).get("content", []):
            if isinstance(block, dict) and block.get("type") == "tool_result":
                return "tool_result", not block.get("is_error", False)
    if harness == "gemini" and kind == "tool_result":
        ok = record.get("status") == "success"
        if record.get("tool_id", "").startswith("run_shell_command"):
            import re
            code = re.search(r"(?m)^H10_VERIFY_EXIT=(\d+)$", record.get("output", ""))
            ok = ok and bool(code and code.group(1) == "0")
        return record.get("tool_name", "tool_result"), ok
    if harness == "opencode" and kind == "tool_use":
        part = record.get("part", {})
        state = part.get("state", {})
        return part.get("tool", "tool_use"), (state.get("status") == "completed"
                                               and state.get("metadata", {}).get("exit", 0) == 0)
    return None


if __name__ == "__main__":
    main()
