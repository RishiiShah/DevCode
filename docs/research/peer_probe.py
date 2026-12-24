"""DC-023 offline probe. Run inside disposable, disconnected Linux with dummy profiles only."""

import json
import os
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import tiktoken
from peer_wire import _declared_tools, _tool_call_for

if len(Path("/proc/net/route").read_text().splitlines()) != 1:
    raise SystemExit("Disconnect networking before running this fixture")
enc = tiktoken.get_encoding("cl100k_base")
prompt = "Fix this Python bug: def area(w, h): return w + h. Return only the corrected expression. Do not use tools."
followup_prompt = "Now return the time complexity in big-O notation only."
tool_loop_prompt = "Read note.txt and return its exact single-word contents."
edit_prompt = "Replace sentinel_ok with edited_ok in note.txt and return edited_ok."
failed_test_prompt = (
    "Run python3 test.py, fix the failing bug in app.py, and rerun python3 test.py."
)
extended_session_prompt = "Read each step file in order, then return extended_ok."
answer = "w * h"
tool_loop_answer = "sentinel_ok"
edit_answer = "edited_ok"
edit_test_command = (
    "python3 -c \"from pathlib import Path; "
    "assert Path('note.txt').read_text().strip() == 'edited_ok'\""
)
failed_test_answer = "fixed_ok"
extended_session_answer = "extended_ok"
extended_files = [f"step_{i}.txt" for i in range(8)]
_mode_prompts = {
    "tool-loop": tool_loop_prompt,
    "edit": edit_prompt,
    "failed-test": failed_test_prompt,
    "extended-session": extended_session_prompt,
}
_mode_answers = {
    "tool-loop": tool_loop_answer,
    "edit": edit_answer,
    "failed-test": failed_test_answer,
    "extended-session": extended_session_answer,
}
requests = []
_req_start = None
_prev_wire_lines = set()
_mode = "single"
_script_request_index = 0


def _scripted_call(index, has_scope=False):
    if _mode == "tool-loop":
        if index == 0:
            return "read", {"path": "note.txt"}
        return None
    if _mode == "edit":
        edit_call = (
            "edit",
            {
                "path": "note.txt",
                "old": tool_loop_answer,
                "new": edit_answer,
                "content": edit_answer + "\n",
            },
        )
        read_call = ("read", {"path": "note.txt"})
        if has_scope:
            steps = [
                ("scope", {"files": ["note.txt"], "reason": "Update note.txt"}),
                ("shell", {"command": edit_test_command}),
                read_call,
                edit_call,
                ("shell", {"command": edit_test_command}),
            ]
        else:
            steps = [read_call, edit_call]
        return steps[index] if index < len(steps) else None
    if _mode == "failed-test":
        if has_scope:
            if index == 0:
                return "scope", {
                    "files": ["app.py", "test.py"],
                    "reason": "Fix add() and verify test.py",
                }
            index -= 1
        if index == 0:
            return "shell", {"command": "python3 test.py"}
        if index == 1:
            return "read", {"path": "app.py"}
        if index == 2:
            return "edit", {
                "path": "app.py",
                "old": "return a - b",
                "new": "return a + b",
                "content": "def add(a, b):\n    return a + b\n",
            }
        if index == 3:
            return "shell", {"command": "python3 test.py"}
        return None
    if _mode == "extended-session":
        if index < len(extended_files):
            return "read", {"path": extended_files[index]}
        return None
    return None


def _wire_metrics(body, wire):
    """Return (tokens, has_tools, tool_schema_tokens, repeated_tokens, tool_source, top_keys)."""
    tok = len(enc.encode_ordinary(wire))
    top_keys = sorted(body.keys())
    tools = body.get("tools")
    tool_source = "none"
    if tools:
        tool_source = "tools"
    elif body.get("functions"):
        tools = body["functions"]
        tool_source = "functions"
    elif body.get("toolConfig") or body.get("tool_config"):
        tools = body.get("toolConfig") or body.get("tool_config")
        tool_source = "tool_config"
    # Codex Responses API can serialize namespace/custom/function tools inside `tools`
    # or occasionally inside `input` items of type `function_call_output`/developer notes.
    tool_tok = (
        len(
            enc.encode_ordinary(
                json.dumps(tools, sort_keys=True, separators=(",", ":"))
            )
        )
        if tools
        else 0
    )
    global _prev_wire_lines
    chunks = {
        c
        for c in json.dumps(body.get("messages") or body.get("input") or [], sort_keys=True).split('"content"')
        if len(c) > 40
    }
    repeated = sum(len(enc.encode_ordinary(c)) for c in (chunks & _prev_wire_lines))
    _prev_wire_lines = chunks
    return tok, bool(tools), tool_tok, repeated, tool_source, top_keys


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
        tok, has_tools, tool_tok, repeated_tok, tool_source, top_keys = _wire_metrics(body, wire)
        now = time.monotonic()
        elapsed_ms = round((now - _req_start) * 1000, 1) if _req_start else 0.0
        tool_types = (
            sorted({t.get("type", "?") for t in body["tools"] if isinstance(t, dict)})
            if isinstance(body.get("tools"), list)
            else []
        )
        requests.append(
            {
                "path": path,
                "tokens": tok,
                "has_prompt": _mode_prompts.get(_mode, prompt) in wire,
                "has_tools": has_tools,
                "tool_source": tool_source,
                "tool_types": tool_types,
                "top_keys": top_keys,
                "tool_schema_tokens": tool_tok,
                "repeated_tokens": repeated_tok,
                "latency_ms": elapsed_ms,
                "mono_ts": now,
            }
        )
        model = body.get("model", "test")
        global _script_request_index
        has_conversation_tools = (
            path.endswith("/responses")
            or "generatecontent" in path.lower()
            or bool(
                body.get("tools")
                or body.get("functions")
                or body.get("toolConfig")
                or body.get("tool_config")
            )
        )
        scripted = None
        step_index = _script_request_index
        if has_conversation_tools:
            _script_request_index += 1
            scripted = _scripted_call(
                step_index, "declare_scope" in _declared_tools(body)
            )
        if scripted is not None:
            kind, values = scripted
            tc_name, tc_input = _tool_call_for(body, path, kind, values)
            if path.endswith("/responses"):
                fc = {
                    "type": "function_call",
                    "id": f"fc_{step_index}",
                    "call_id": f"call_{step_index}",
                    "name": tc_name,
                    "arguments": json.dumps(tc_input),
                    "status": "completed",
                }
                res = {
                    "object": "response",
                    "id": f"resp_tc_{step_index}",
                    "model": model,
                    "output": [fc],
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
                            "item": fc,
                        },
                        {"type": "response.completed", "response": res},
                    ],
                    True,
                )
                return
            elif path.endswith("/messages"):
                tc_block = {
                    "type": "tool_use",
                    "id": f"toolu_{step_index}",
                    "name": tc_name,
                    "input": tc_input,
                }
                msg = {
                    "id": f"msg_tc_{step_index}",
                    "type": "message",
                    "role": "assistant",
                    "model": model,
                    "content": [tc_block],
                    "stop_reason": "tool_use",
                    "usage": {"input_tokens": 10, "output_tokens": 8},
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
                            "content_block": dict(tc_block, input={}),
                        },
                        {
                            "type": "content_block_delta",
                            "index": 0,
                            "delta": {
                                "type": "input_json_delta",
                                "partial_json": json.dumps(tc_input),
                            },
                        },
                        {"type": "content_block_stop", "index": 0},
                        {
                            "type": "message_delta",
                            "delta": {"stop_reason": "tool_use", "stop_sequence": None},
                            "usage": {"output_tokens": 8},
                        },
                        {"type": "message_stop"},
                    ],
                    True,
                )
                return
            elif "generatecontent" in path.lower():
                result = {
                    "candidates": [
                        {
                            "index": 0,
                            "content": {
                                "role": "model",
                                "parts": [
                                    {
                                        "functionCall": {
                                            "name": tc_name,
                                            "args": tc_input,
                                        }
                                    }
                                ],
                            },
                            "finishReason": "STOP",
                        }
                    ]
                }
                return self.reply([result], True) if "stream" in path else self.reply(result)
            else:
                tc_args = json.dumps(tc_input)
                result = {
                    "id": f"chatcmpl-tc-{step_index}",
                    "model": model,
                    "created": 1,
                    "object": "chat.completion",
                }
                tc = {
                    "index": 0,
                    "id": f"call_{step_index}",
                    "type": "function",
                    "function": {"name": tc_name, "arguments": tc_args},
                }
                if body.get("stream"):
                    result["object"] += ".chunk"
                    return self.reply(
                        [
                            dict(
                                result,
                                choices=[
                                    {
                                        "index": 0,
                                        "delta": {"role": "assistant", "tool_calls": [tc]},
                                        "finish_reason": None,
                                    }
                                ],
                            ),
                            dict(
                                result,
                                choices=[
                                    {"index": 0, "delta": {}, "finish_reason": "tool_calls"}
                                ],
                            ),
                        ],
                        True,
                    )
                return self.reply(
                    dict(
                        result,
                        choices=[
                            {
                                "index": 0,
                                "message": {"role": "assistant", "content": None, "tool_calls": [tc]},
                                "finish_reason": "tool_calls",
                            }
                        ],
                    )
                )
        active_answer = _mode_answers.get(_mode, answer)
        if path.endswith("/responses"):
            item = {
                "id": "msg_1",
                "type": "message",
                "role": "assistant",
                "status": "completed",
                "content": [{"type": "output_text", "text": active_answer, "annotations": []}],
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
                "content": [{"type": "text", "text": active_answer}],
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
                        "delta": {"type": "text_delta", "text": active_answer},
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
                        "content": {"role": "model", "parts": [{"text": active_answer}]},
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
            content = {"role": "assistant", "content": active_answer}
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
args = list(sys.argv[1:])
mode = "single"
if "--mode" in args:
    mi = args.index("--mode")
    mode = args[mi + 1]
    del args[mi : mi + 2]
mode = {
    "editing": "edit",
    "failed_test": "failed-test",
    "extended_session": "extended-session",
    "tool_loop": "tool-loop",
}.get(mode, mode)
valid_modes = {"single", "multi-turn", "tool-loop", "edit", "failed-test", "extended-session"}
if mode not in valid_modes:
    raise SystemExit(f"Unsupported mode '{mode}'. Choose one of: {sorted(valid_modes)}")
_mode = mode
active_prompt = _mode_prompts.get(mode, prompt)
commands = {
    "devcode": ["--profile", "build", "--output", "jsonl", active_prompt],
    "pi": ["--provider", "fixture", "--model", model, "--no-session", "-p", active_prompt],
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
        active_prompt,
    ],
    "codex": [
        "exec",
        "-m",
        model,
        "--skip-git-repo-check",
        "--ephemeral",
        "-c",
        'model_provider="fixture"',
        "-c",
        'model_providers.fixture={name="fixture",base_url="'
        + base
        + '/v1",wire_api="responses"}',
        active_prompt,
    ],
    "opencode": ["run", "-m", "fixture/" + model, active_prompt],
    "claude": ["-p", active_prompt, "--no-session-persistence"],
    "gemini": ["-m", "gemini-2.5-flash", "-p", active_prompt],
}
if mode == "multi-turn":
    commands["devcode"] = ["--profile", "build", "--plain"]
elif mode in ("edit", "failed-test"):
    commands["devcode"] = [
        "--profile",
        "build",
        "--output",
        "jsonl",
        "--yes",
        active_prompt,
    ]
    commands["claude"] = [
        "-p",
        active_prompt,
        "--no-session-persistence",
        "--dangerously-skip-permissions",
    ]
    commands["gemini"] = [
        "-m",
        "gemini-2.5-flash",
        "--approval-mode",
        "yolo",
        "-p",
        active_prompt,
    ]
    commands["opencode"] = ["run", "--auto", "-m", "fixture/" + model, active_prompt]
    commands["codex"] = [
        "exec",
        "-m",
        model,
        "--skip-git-repo-check",
        "--ephemeral",
        "--dangerously-bypass-approvals-and-sandbox",
        "-c",
        'model_provider="fixture"',
        "-c",
        'model_providers.fixture={name="fixture",base_url="'
        + base
        + '/v1",wire_api="responses"}',
        active_prompt,
    ]

tool_modes = {"tool-loop", "edit", "failed-test", "extended-session"}
default_names = [
    name
    for name in commands
    if not (name == "aider" and mode in tool_modes)
]

failed = []
for name in args or default_names:
    requests.clear()
    _prev_wire_lines = set()
    _script_request_index = 0
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        cwd = home / "repo"
        cwd.mkdir()
        (cwd / "note.txt").write_text(tool_loop_answer + "\n")
        if mode == "failed-test":
            (cwd / "app.py").write_text("def add(a, b):\n    return a - b\n")
            (cwd / "test.py").write_text(
                "import sys\n"
                "sys.dont_write_bytecode = True\n"
                "from app import add\n"
                "assert add(2, 3) == 5\n"
                "print('PASS')\n"
            )
        if mode in ("edit", "failed-test"):
            test_command = (
                "python3 test.py" if mode == "failed-test" else edit_test_command
            )
            (cwd / ".devcode.json").write_text(
                json.dumps({"verification": {"test_command": test_command}})
            )
        if mode == "extended-session":
            for i, filename in enumerate(extended_files):
                (cwd / filename).write_text(f"extended_sentinel_{i}\n")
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
            # A1: custom/mock endpoints belong in user-trusted settings.json, not repo .devcode.json.
            cfg_dir = home / ".config" / "devcode"
            cfg_dir.mkdir(parents=True, exist_ok=True)
            env["DEVCODE_CONFIG_DIR"] = str(cfg_dir)
            (cfg_dir / "settings.json").write_text(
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
                IS_SANDBOX="1",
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
            _req_start = time.monotonic()
            stdin_data = (
                f"{prompt}\n{followup_prompt}\n/exit\n"
                if mode == "multi-turn" and name == "devcode"
                else None
            )
            timeout = 60 if mode in ("failed-test", "extended-session") else 35
            p = subprocess.run(
                [name, *commands[name]],
                cwd=cwd,
                input=stdin_data,
                check=False,
                env=env,
                text=True,
                capture_output=True,
                timeout=timeout,
            )
            expected = _mode_answers.get(mode, answer)
            fixture_ok = True
            if mode == "edit":
                fixture_ok = (cwd / "note.txt").read_text().strip() == edit_answer
            elif mode == "failed-test":
                fixture_ok = "return a + b" in (cwd / "app.py").read_text()
            if (
                p.returncode
                or expected not in p.stdout
                or not any(r["has_prompt"] for r in requests)
                or not fixture_ok
            ):
                failed.append(name)
            proc_end = time.monotonic()
            total_wall_ms = round((proc_end - _req_start) * 1000, 1)
            startup_ms = requests[0]["latency_ms"] if requests else total_wall_ms
            teardown_ms = (
                round((proc_end - requests[-1]["mono_ts"]) * 1000, 1)
                if requests
                else 0.0
            )
            between_req_ms = [
                round((requests[i]["mono_ts"] - requests[i - 1]["mono_ts"]) * 1000, 1)
                for i in range(1, len(requests))
            ]
            tok_seq = [r["tokens"] for r in requests]
            growth = [tok_seq[i] - tok_seq[i - 1] for i in range(1, len(tok_seq))]
            summary = {
                "harness": name,
                "mode": mode,
                "exit_code": p.returncode,
                "answered": expected in p.stdout,
                "fixture_ok": fixture_ok,
                "requests": len(requests),
                "tokens_per_request": tok_seq,
                "cumulative_tokens": sum(tok_seq),
                "context_growth": growth,
                "tool_schema_tokens": [r["tool_schema_tokens"] for r in requests],
                "tool_sources": [r["tool_source"] for r in requests],
                "tool_types": [r["tool_types"] for r in requests],
                "top_keys": requests[0]["top_keys"] if requests else [],
                "repeated_tokens": [r["repeated_tokens"] for r in requests],
                "startup_to_first_req_ms": startup_ms,
                "between_req_ms": between_req_ms,
                "teardown_ms": teardown_ms,
                "total_wall_ms": total_wall_ms,
                "latency_ms": [r["latency_ms"] for r in requests],
            }
            print(json.dumps(summary), flush=True)
        except subprocess.TimeoutExpired:
            failed.append(name)
server.shutdown()
if failed:
    raise SystemExit(f"Incomplete results for {failed}")
