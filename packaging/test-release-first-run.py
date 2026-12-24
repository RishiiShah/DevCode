#!/usr/bin/env python3
"""Exercise a native release binary against a loopback-only scripted provider."""
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading


class Provider(http.server.BaseHTTPRequestHandler):
    calls = 0
    responses = []

    def do_POST(self):
        self.rfile.read(int(self.headers["Content-Length"]))
        Provider.calls += 1
        response = Provider.responses.pop(0) if Provider.responses else {
            "choices": [{"message": {"role": "assistant", "content": "Done"}, "finish_reason": "stop"}]
        }
        body = json.dumps(response).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def main():
    binary = str(Path(sys.argv[1]).resolve())
    with tempfile.TemporaryDirectory() as temp, http.server.HTTPServer(("127.0.0.1", 0), Provider) as server:
        root = Path(temp)
        config = root / "config"
        config.mkdir()
        (config / "settings.json").write_text(json.dumps({"provider": {
            "kind": "openai_compat", "base_url": f"http://127.0.0.1:{server.server_port}",
            "api_key_env": "", "model": "scripted", "context_window": 16384,
        }}))
        env = {"PATH": os.defpath, "HOME": temp, "DEVCODE_CONFIG_DIR": str(config),
               "DEVCODE_STATE_DIR": str(root / "state"), "DEVCODE_CREDENTIALS_STORE": "file",
               "DEVCODE_STREAM": "0"}
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            def answer():
                return {"choices": [{"message": {"role": "assistant", "content": "Done"},
                                     "finish_reason": "stop"}]}

            def tool(name, args):
                return {"choices": [{"message": {"role": "assistant", "tool_calls": [{
                    "id": f"call-{name}", "type": "function",
                    "function": {"name": name, "arguments": json.dumps(args)}
                }]}, "finish_reason": "tool_calls"}]}

            Provider.responses = [answer()]
            result = subprocess.run([binary, "--output", "jsonl", "--profile", "ask",
                                     "Explain the test setup"], cwd=root, env=env,
                                    text=True, capture_output=True, timeout=30)
            records = [json.loads(line) for line in result.stdout.splitlines()]
            assert result.returncode == 0, (result.stdout, result.stderr)
            assert records[-1]["status"] == "readonly", records
            assert records[-1]["exit_reason"] == "completed", records
            assert Provider.calls == 1, Provider.calls
            (root / "src").mkdir()
            (root / "src/value.rs").write_text("pub fn value() -> i32 { 2 }\n")
            command = "grep -q ' 3 ' src/value.rs"
            (root / ".devcode.json").write_text(json.dumps({
                "verification": {"test_command": command}
            }))
            Provider.responses = [
                tool("run_command", {"command": command}),
                tool("declare_scope", {"files": ["src/value.rs"], "reason": "Fix value"}),
                tool("write_file", {"path": "src/value.rs", "content": "pub fn value() -> i32 { 3 }\n"}),
                tool("run_command", {"command": command}), answer(),
            ]
            result = subprocess.run([binary, "--output", "jsonl", "--profile", "build",
                                     "--yes", "Fix the value"], cwd=root, env=env,
                                    text=True, capture_output=True, timeout=30)
            records = [json.loads(line) for line in result.stdout.splitlines()]
            assert result.returncode == 0, (result.stdout, result.stderr)
            assert records[-1]["status"] == "verified", records
            assert (root / "src/value.rs").read_text() == "pub fn value() -> i32 { 3 }\n"
            assert not Provider.responses
            assert Provider.calls == 6, Provider.calls
        finally:
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    main()
