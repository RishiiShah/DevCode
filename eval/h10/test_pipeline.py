"""Offline checks for corpus, grading, limits, reporting and adapter protocol."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import container_adapter
from corpus import TASKS
from checks import ACCEPT, REGRESSION
from scripts import ANSWERS, SOLUTIONS
from evaluate import Ledger, Limits, Meter, Stop, check, materialize, summarize, trial


class PipelineTests(unittest.TestCase):
    def test_grader_requires_checks_to_finish(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "app.py").write_text("import os\nos._exit(0)\n")
            self.assertFalse(check(root, "assert False", 10))
            (root / "app.py").write_text("value = 1\n")
            self.assertTrue(check(root, "assert a.value == 1", 10))
            self.assertFalse(check(root, "assert a.value == 2", 10))

    def test_corpus_and_baselines(self):
        self.assertEqual(len(TASKS), 20)
        ids = {t["id"] for t in TASKS}
        self.assertEqual(len(ids), 20)
        self.assertEqual(ids, set(ACCEPT))
        self.assertEqual(ids, set(REGRESSION))
        self.assertEqual(ids, set(SOLUTIONS) | set(ANSWERS))
        for category in ("debugging", "feature", "refactoring", "exploration"):
            self.assertEqual(sum(t["category"] == category for t in TASKS), 5)
        for task in TASKS:
            with self.subTest(task=task["id"]), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                materialize(task, root)
                self.assertFalse(check(root, ACCEPT[task["id"]], 10))
                self.assertTrue(check(root, REGRESSION[task["id"]], 10))

    def test_outcomes(self):
        task = TASKS[5]
        for mode, success, failure in [
            ("correct", True, None), ("wrong", False, "acceptance"),
            ("false", False, "acceptance"), ("unrelated", False, "unrelated"),
            ("regression", False, "regression"), ("retry", True, None),
            ("interrupted", False, "interrupted"),
        ]:
            with self.subTest(mode=mode):
                grade, trace = trial(task, mode, Limits(), Ledger(), 1)
                self.assertEqual(grade["success"], success)
                if failure:
                    self.assertIn(failure, grade["failures"])
                self.assertTrue(trace)
                if mode == "retry":
                    self.assertEqual(grade["recovery_attempts"], 1)

    def test_all_scripted_solutions(self):
        for task in TASKS:
            with self.subTest(task=task["id"]):
                good, _ = trial(task, "correct", Limits(), Ledger(), 1)
                bad, _ = trial(task, "wrong", Limits(), Ledger(), 1)
                self.assertTrue(good["success"], good)
                self.assertFalse(bad["success"], bad)

    def test_budgets(self):
        from dataclasses import replace
        for field, value, reason in [
            ("requests", 0, "request_budget"), ("input_tokens", 99, "token_budget"),
            ("output_tokens", 39, "token_budget"), ("total_tokens", 139, "token_budget"),
            ("task_nusd", 1, "task_spend"), ("suite_nusd", 1, "suite_spend"),
        ]:
            with self.subTest(field=field):
                grade, _ = trial(TASKS[0], "correct", replace(Limits(), **{field: value}), Ledger(), 1)
                self.assertEqual(grade["reason"], reason)
                self.assertEqual(grade["cost_nusd"], 0)
        meter = Meter(replace(Limits(), retries=0), Ledger())
        with self.assertRaisesRegex(Stop, "retry_budget"):
            meter.charge(1, 1, retry=True)
        with self.assertRaisesRegex(Stop, "unknown_usage"):
            meter.charge(None, 1)
        with self.assertRaises(ValueError):
            replace(Limits(), input_nusd=0).validate()
        ledger = Ledger()
        limit = replace(Limits(), suite_nusd=2 * (100 * 2000 + 40 * 8000))
        self.assertTrue(trial(TASKS[0], "correct", limit, ledger, 1)[0]["success"])
        self.assertTrue(trial(TASKS[1], "correct", limit, ledger, 1)[0]["success"])
        self.assertEqual(trial(TASKS[2], "correct", limit, ledger, 1)[0]["reason"], "suite_spend")

    def test_summary(self):
        grades = [trial(TASKS[0], mode, Limits(), Ledger(), 1)[0] for mode in ("correct", "wrong")]
        result = summarize(grades)
        self.assertEqual(result["correct"]["success_rate"], 1)
        self.assertIsNone(result["wrong"]["usd_per_success"])
        self.assertEqual(result["wrong"]["false_completions"], 1)

    def test_bridge_protocol_without_docker(self):
        # Execute only the trusted reference adapter locally; no container or provider calls.
        script = Path(__file__).resolve().parent / "reference_adapter.py"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            materialize(TASKS[0], root)
            import subprocess
            original = subprocess.Popen

            def launch(command, **kwargs):
                if command == ["reference-test"]:
                    return original([sys.executable, "-I", "-B", str(script)], cwd=root, **kwargs)
                return original(command, **kwargs)

            with patch.object(container_adapter, "docker_run", return_value=["reference-test"]), \
                 patch.object(container_adapter, "cleanup"), patch.object(subprocess, "Popen", side_effect=launch):
                meter, trace = Meter(Limits(), Ledger()), []
                container_adapter.run_adapter(TASKS[0], root, "unused", meter, trace, Stop)
            self.assertEqual(meter.requests, 3)
            self.assertTrue(check(root, ACCEPT["d01"], 10))
            self.assertEqual(sum(e["event"] == "tool" for e in trace), 2)
        self.assertFalse(container_adapter.image_id("latest"))
        self.assertTrue(container_adapter.image_id("sha256:" + "a" * 64))
        command = container_adapter.docker_run(Path("/tmp/example"), "sha256:" + "a" * 64, ["python3"], True)
        self.assertIn("none", command)
        self.assertIn("--pull", command)
        self.assertIn("readonly", command[command.index("--mount") + 1])


if __name__ == "__main__":
    unittest.main()
