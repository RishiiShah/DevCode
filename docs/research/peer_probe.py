"""DC-023 offline probe. Run inside disposable, disconnected Linux with dummy profiles only."""

import json
import os
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import tiktoken

if len(Path("/proc/net/route").read_text().splitlines()) != 1:
    raise SystemExit("Disconnect networking before running this fixture")
enc = tiktoken.get_encoding("cl100k_base")
prompt = "Fix this Python bug: def area(w, h): return w + h. Return only the corrected expression. Do not use tools."
answer = "w * h"
requests = []


class Stub(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.reply({"data": []})

    def reply(self, data, stream=False):
        if stream:
            text = "".join(
                ("event: " + d["type"] + "\n" if "type" in d else "")
                + "data: "
                + json.dumps(d)
                + "\n\n"
                for d in data
            )
            if "chat/completions" in self.path:
                text += "data: [DONE]\n\n"
        else:
            text = json.dumps(data)
        self.send_response(200)
        self.send_header(
            "Content-Type", "text/event-stream" if stream else "application/json"
        )
        self.send_header("Content-Length", str(len(text.encode())))
        self.end_headers()
        self.wfile.write(text.encode())

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        path = self.path.split("?")[0]
        if "count" in path.lower():
            self.reply({"input_tokens": 10, "totalTokens": 10})
            return
        wire = json.dumps(
            body, sort_keys=True, separators=(",", ":"), ensure_ascii=False
        )
        requests.append((path, len(enc.encode_ordinary(wire)), prompt in wire))
        model = body.get("model", "test")
        if path.endswith("/responses"):
            item = {
                "id": "msg_1",
                "type": "message",
                "role": "assistant",
                "status": "completed",
                "content": [{"type": "output_text", "text": answer, "annotations": []}],
            }
            res = {
                "object": "response",
                "id": "resp_1",
                "model": model,
                "output": [item],
                "status": "completed",
                "created_at": 1,
            }
            self.reply(
                [
                    {
                        "type": "response.created",
                        "response": dict(res, output=[], status="in_progress"),
                    },
                    {
                        "type": "response.output_item.done",
                        "output_index": 0,
                        "item": item,
                    },
                    {"type": "response.completed", "response": res},
                ],
                True,
            )
        elif path.endswith("/messages"):
            msg = {
                "id": "msg_1",
                "type": "message",
                "role": "assistant",
                "model": model,
                "content": [{"type": "text", "text": answer}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 10, "output_tokens": 2},
            }
            if not body.get("stream"):
                return self.reply(msg)
            self.reply(
                [
                    {
                        "type": "message_start",
                        "message": dict(msg, content=[], stop_reason=None),
                    },
                    {
                        "type": "content_block_start",
                        "index": 0,
                        "content_block": {"type": "text", "text": ""},
                    },
                    {
                        "type": "content_block_delta",
                        "index": 0,
                        "delta": {"type": "text_delta", "text": answer},
                    },
                    {"type": "content_block_stop", "index": 0},
                    {
                        "type": "message_delta",
                        "delta": {"stop_reason": "end_turn", "stop_sequence": None},
                        "usage": {"output_tokens": 2},
                    },
                    {"type": "message_stop"},
                ],
                True,
            )
        elif "generatecontent" in path.lower():
            result = {
                "candidates": [
                    {
                        "index": 0,
                        "content": {"role": "model", "parts": [{"text": answer}]},
                        "finishReason": "STOP",
                    }
                ]
            }
            if "stream" in path:
                return self.reply([result], True)
            self.reply(result)
        else:
            result = {
                "id": "chatcmpl-1",
                "model": model,
                "created": 1,
                "object": "chat.completion",
            }
            content = {"role": "assistant", "content": answer}
            if body.get("stream"):
                result["object"] += ".chunk"
                return self.reply(
                    [
                        dict(
                            result,
                            choices=[
                                {"index": 0, "delta": content, "finish_reason": None}
                            ],
                        ),
                        dict(
                            result,
                            choices=[
                                {"index": 0, "delta": {}, "finish_reason": "stop"}
                            ],
                        ),
                    ],
                    True,
                )
            self.reply(
                dict(
                    result,
                    choices=[{"index": 0, "message": content, "finish_reason": "stop"}],
                )
            )


server = ThreadingHTTPServer(("127.0.0.1", 0), Stub)
threading.Thread(target=server.serve_forever, daemon=True).start()
base = "http://127.0.0.1:" + str(server.server_port)
model = "gpt-4o"
commands = {
    "devcode": ["--profile", "build", "--output", "jsonl", prompt],
    "pi": ["--provider", "fixture", "--model", model, "--no-session", "-p", prompt],
    "aider": [
        "--no-git",
        "--no-check-update",
        "--no-analytics",
        "--no-stream",
        "--model",
        "openai/" + model,
        "--openai-api-base",
        base + "/v1",
        "--message",
        prompt,
    ],
    "codex": [
        "exec",
        "--skip-git-repo-check",
        "--ephemeral",
        "-c",
        'model_provider="fixture"',
        "-c",
        'model_providers.fixture={name="fixture",base_url="'
        + base
        + '/v1",wire_api="responses"}',
        prompt,
    ],
    "opencode": ["run", "-m", "fixture/" + model, prompt],
    "claude": ["-p", prompt, "--no-session-persistence"],
    "gemini": ["-m", "gemini-2.5-flash", "-p", prompt],
}
failed = []
for name in sys.argv[1:] or commands:
    requests.clear()
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        cwd = home / "repo"
        cwd.mkdir()
        env = {
            "PATH": os.environ["PATH"],
            "HOME": tmp,
            "TERM": "dumb",
            "CI": "true",
            "LANG": "C.UTF-8",
            "NO_COLOR": "1",
            "DEVCODE_CREDENTIALS_STORE": "file",
            "DEVCODE_STREAM": "0",
        }
        if name == "devcode":
            (cwd / ".devcode.json").write_text(
                json.dumps(
                    {
                        "provider": {
                            "kind": "openai_compat",
                            "base_url": base + "/v1",
                            "api_key_env": "",
                            "model": model,
                            "context_window": 128000,
                        }
                    }
                )
            )
        if name == "pi":
            env["PI_CODING_AGENT_DIR"] = tmp
            (home / "models.json").write_text(
                json.dumps(
                    {
                        "providers": {
                            "fixture": {
                                "baseUrl": base + "/v1",
                                "api": "openai-completions",
                                "apiKey": "dummy",
                                "models": [{"id": model, "name": model}],
                            }
                        }
                    }
                )
            )
        if name == "opencode":
            env["OPENCODE_CONFIG_CONTENT"] = json.dumps(
                {
                    "provider": {
                        "fixture": {
                            "npm": "@ai-sdk/openai-compatible",
                            "options": {"baseURL": base + "/v1", "apiKey": "dummy"},
                            "models": {model: {"name": model}},
                        }
                    }
                }
            )
            env["OPENCODE_DISABLE_MODELS_FETCH"] = "1"
        if name == "aider":
            env.update(OPENAI_API_KEY="dummy", LITELLM_LOCAL_MODEL_COST_MAP="True")
        if name == "claude":
            env.update(
                ANTHROPIC_BASE_URL=base,
                ANTHROPIC_API_KEY="dummy",
                CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1",
            )
        if name == "gemini":
            (home / ".gemini").mkdir()
            (home / ".gemini/settings.json").write_text(
                json.dumps({"security": {"auth": {"selectedType": "gemini-api-key"}}})
            )
            env.update(
                GEMINI_CLI_TRUST_WORKSPACE="true",
                GEMINI_API_KEY="dummy",
                GOOGLE_GEMINI_BASE_URL=base,
            )
        try:
            p = subprocess.run(
                [name, *commands[name]],
                cwd=cwd,
                check=False,
                env=env,
                text=True,
                capture_output=True,
                timeout=35,
            )
            if (
                p.returncode
                or answer not in p.stdout
                or not any(r[2] for r in requests)
            ):
                failed.append(name)
            print(
                name,
                p.returncode,
                answer in p.stdout,
                [r[1] for r in requests],
                flush=True,
            )
        except subprocess.TimeoutExpired:
            failed.append(name)
server.shutdown()
if failed:
    raise SystemExit(f"Incomplete results for {failed}")
