"""Checks for the production bridge scripts and shared wire mapping."""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "docs/research"))
from peer_wire import _declared_tools, _tool_call_for
from corpus import TASKS
from public_checks import PUBLIC
from trajectories import SCENARIOS, operations, turns, VERIFY
from trajectories import aider_reply, harness_unsupported
from peer_protocol import encode, tool_calls
from real_bridge import peer_event
from build_real import source_hashes
import tempfile


class RealBridgeTests(unittest.TestCase):
    def test_build_source_provenance(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("Cargo.toml", "Cargo.lock", "eval/h10/build_real.py",
                         "eval/h10/Dockerfile.real", "eval/h10/real_bridge.py",
                         "eval/h10/peer_protocol.py", "docs/research/peer_wire.py", "src/main.rs"):
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(name)
            before = source_hashes(root)
            (root / "src/main.rs").write_text("changed")
            self.assertNotEqual(before["src/main.rs"], source_hashes(root)["src/main.rs"])
            self.assertNotIn(".env", before)

    def test_shell_exit_telemetry(self):
        gemini = dict(type="tool_result", tool_id="run_shell_command__1", status="success")
        self.assertFalse(peer_event("gemini", dict(gemini, output="FAILED\nH10_VERIFY_EXIT=1\n"))[1])
        self.assertTrue(peer_event("gemini", dict(gemini, output="OK\nH10_VERIFY_EXIT=0\n"))[1])
        self.assertFalse(peer_event("gemini", dict(gemini, output="missing marker"))[1])
        opencode = dict(type="tool_use", part=dict(tool="bash", state=dict(
            status="completed", metadata=dict(exit=1))))
        self.assertFalse(peer_event("opencode", opencode)[1])

    def test_peer_protocols(self):
        body = {"tools": [{"name": "Read", "input_schema": {"properties": {"file_path": {"type": "string"}}}}]}
        calls = tool_calls(body, "/v1/messages", [{"kind": "malformed", "values": {"path": "app.py"}}])
        self.assertEqual(calls, [("Read", {"file_path": "app.py"}, True)])
        for peer, marker in [("codex", "response.completed"), ("claude", "input_json_delta"),
                             ("gemini", "functionCall"), ("opencode", "tool_calls")]:
            content_type, data = encode(peer, {"stream": True, "_path": ":streamGenerateContent"}, calls, None)
            self.assertEqual(content_type, "text/event-stream")
            self.assertIn(marker, data.decode())
        task = next(t for t in TASKS if t["id"] == "f03")
        self.assertIn("app.py\n```", aider_reply(task, "correct", 0))
        self.assertTrue(harness_unsupported("aider", "malformed"))
        self.assertIsNone(harness_unsupported("codex", "malformed"))

    def test_trajectories(self):
        task = next(t for t in TASKS if t["id"] == "f03")
        for scenario in SCENARIOS:
            for scope in (False, True):
                with self.subTest(scenario=scenario, scope=scope):
                    steps = operations(task, scenario, scope)
                    self.assertEqual(bool(steps[0] and steps[0].get("kind") == "scope"), scope)
        reads = [s for s in operations(task, "repeat", False) if s and s["kind"] == "read"]
        self.assertEqual({s["values"]["path"] for s in reads}, {"missing.txt"})
        self.assertEqual(operations(task, "interrupted", False)[-1], "interrupt")
        self.assertTrue(any(s and s.get("kind") == "shell" and s["values"]["command"] == VERIFY
                            for s in operations(task, "recovery", False) if isinstance(s, dict)))
        self.assertEqual([step["kind"] for step in turns(task, "correct", True)[0]],
                         ["scope", "read"])
        self.assertEqual(turns(task, "correct", True)[0][0]["kind"], "scope")
        self.assertEqual(len(turns(task, "correct", True)), 5)
        self.assertEqual(len(turns(task, "correct", False)), 5)
        malformed = turns(task, "malformed", True)
        self.assertEqual([step["kind"] for step in malformed[0]], ["scope"])
        self.assertEqual(malformed[1][0]["kind"], "malformed")
        self.assertEqual(turns(task, "false", True), [[operations(task, "false", True)[0]], None])
        self.assertEqual(turns(task, "interrupted", True)[-1], "interrupt")
        self.assertEqual(set(PUBLIC), {t["id"] for t in TASKS})

    def test_tool_mapping(self):
        for name, path_key in [("read_file", "path"), ("read", "path")]:
            body = {"tools": [{"type": "function", "function": {
                "name": name, "parameters": {"type": "object", "properties": {path_key: {"type": "string"}}}
            }}]}
            self.assertIn(name, _declared_tools(body))
            self.assertEqual(_tool_call_for(body, "/v1/chat/completions", "read", {"path": "app.py"}),
                             (name, {path_key: "app.py"}))
        body = {"tools": [{"type": "function", "function": {"name": "declare_scope", "parameters": {
            "type": "object", "properties": {"files": {"type": "array"}, "reason": {"type": "string"}}}}}]}
        self.assertEqual(_tool_call_for(body, "/v1/chat/completions", "scope",
                                        {"files": ["app.py"], "reason": "fix"}),
                         ("declare_scope", {"files": ["app.py"], "reason": "fix"}))


if __name__ == "__main__":
    unittest.main()
