#!/usr/bin/env python3
"""Disconnected H10 pipeline. Scripted adapters only; no provider client."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import secrets
import stat
import subprocess
import sys
import tempfile
import time
from dataclasses import asdict, dataclass
from decimal import Decimal, InvalidOperation

from checks import ACCEPT, REGRESSION
from corpus import TASKS
from scripts import ANSWERS, SOLUTIONS

HERE = Path(__file__).resolve().parent
NANO = 1_000_000_000


def digest(data):
    return hashlib.sha256(data).hexdigest()


def write_json(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n")


def materialize(task, root):
    for name, content in task["files"].items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)


def snapshot(root):
    # Never follow links when checking a trial's output.
    result = {}
    for base, dirs, files in os.walk(root, followlinks=False):
        for name in dirs[:] + files:
            path = Path(base) / name
            key = path.relative_to(root).as_posix()
            if path.is_symlink():
                result[key] = "symlink:" + os.readlink(path)
                if name in dirs:
                    dirs.remove(name)
            elif path.is_dir():
                result[key] = "dir:" + str(stat.S_IMODE(path.stat().st_mode))
            elif path.is_file():
                if path.stat().st_size > 8 * 1024 * 1024:
                    result[key] = "oversize"
                else:
                    result[key] = str(stat.S_IMODE(path.stat().st_mode)) + ":" + digest(path.read_bytes())
            else:
                result[key] = "special"
    return result


def check(root, code, timeout, image=None):
    # Checks run after the agent exits; no check files enter its workspace.
    marker = "H10_COMPLETE_" + secrets.token_hex(16)
    program = """import sys, json
sys.path.insert(0, sys.argv[1])
import app as a
def raises(kind, fn, *args):
    try: fn(*args)
    except kind: return
    raise AssertionError('expected ' + kind.__name__)
def answer():
    with open(sys.argv[1] + '/answer.json') as f: return json.load(f)
def uses(fn, helper):
    import ast, inspect
    return any(isinstance(n, ast.Call) and isinstance(n.func, ast.Name) and n.func.id == helper
               for n in ast.walk(ast.parse(inspect.getsource(fn))))
""" + code + "\nprint(" + repr(marker) + ")\n"
    try:
        if image:
            from container_adapter import grade_command
            return grade_command(root, image, ["python3", "-I", "-B", "-c", program, "/workspace"], timeout, marker)
        from grade_process import completed_with_marker
        return completed_with_marker([sys.executable, "-I", "-B", "-c", program, str(root)],
                                     marker, timeout, cwd=root, env={"PATH": os.defpath})
    except (OSError, subprocess.TimeoutExpired):
        return False


@dataclass(frozen=True)
class Limits:
    requests: int = 25
    input_tokens: int = 100_000
    output_tokens: int = 20_000
    total_tokens: int = 120_000
    seconds: float = 300
    retries: int = 2
    task_nusd: int = NANO
    suite_nusd: int = 20 * NANO
    input_nusd: int = 2_000
    output_nusd: int = 8_000

    def validate(self):
        import math
        integers = {k: v for k, v in asdict(self).items() if k != "seconds"}
        if any(type(v) is not int or v < 0 for v in integers.values()) or not math.isfinite(self.seconds) or self.seconds <= 0:
            raise ValueError("limits and prices must be nonnegative; duration must be positive")
        if not self.input_nusd or not self.output_nusd:
            raise ValueError("explicit positive prices required")


class Stop(Exception):
    pass


@dataclass
class Ledger:
    spent: int = 0


@dataclass
class Meter:
    limits: Limits
    ledger: Ledger
    requests: int = 0
    input: int = 0
    output: int = 0
    spent: int = 0
    retries: int = 0

    def __post_init__(self):
        self.limits.validate()

    def charge(self, input_tokens, output_tokens, retry=False):
        # Scripted usage is a binding quote before each request.
        l = self.limits
        if (type(input_tokens) is not int or type(output_tokens) is not int or
                min(input_tokens, output_tokens) < 0):
            raise Stop("unknown_usage")
        cost = input_tokens * l.input_nusd + output_tokens * l.output_nusd
        if retry and self.retries >= l.retries:
            raise Stop("retry_budget")
        if self.requests + 1 > l.requests:
            raise Stop("request_budget")
        if (self.input + input_tokens > l.input_tokens or
                self.output + output_tokens > l.output_tokens or
                self.input + self.output + input_tokens + output_tokens > l.total_tokens):
            raise Stop("token_budget")
        if self.spent + cost > l.task_nusd:
            raise Stop("task_spend")
        if self.ledger.spent + cost > l.suite_nusd:
            raise Stop("suite_spend")
        self.requests += 1
        self.input += input_tokens
        self.output += output_tokens
        self.spent += cost
        self.ledger.spent += cost
        self.retries += int(retry)


def scripted(task, root, mode, meter, trace):
    """Deterministic offline model and tool adapter; never receives grader checks."""
    start = time.monotonic()
    deadline = start + meter.limits.seconds

    def event(kind, **fields):
        trace.append(dict(event=kind, elapsed_ms=round((time.monotonic() - start) * 1000, 3), **fields))

    def request(retry=False):
        if time.monotonic() >= deadline:
            raise Stop("timeout")
        meter.charge(100, 40, retry)
        event("request", input_tokens=100, output_tokens=40, retry=retry)

    request()
    event("tool", name="read", ok=True)
    if mode == "interrupted":
        raise Stop("interrupted")
    if mode == "retry":
        event("tool", name="check", ok=False)
        request(retry=True)
    if mode != "false":
        if task["id"] in ANSWERS:
            (root / "answer.json").write_text(json.dumps(ANSWERS[task["id"]]))
        else:
            (root / "app.py").write_text(SOLUTIONS[task["id"]] if mode != "wrong" else "pass\n")
        event("tool", name="edit", ok=True)
    if mode == "wrong" and task["id"] in ANSWERS:
        (root / "answer.json").write_text("{}")
    if mode == "unrelated":
        (root / "unrelated.txt").write_text("unrelated")
    if mode == "regression":
        # Break a previously public API after applying the requested change.
        symbol = {
            "d01": "Counter", "d02": "median", "d03": "retry", "d04": "valid",
            "d05": "resolve", "f01": "build_parser", "f02": "count",
            "f03": "identity", "f04": "identity", "f05": "identity",
            "r01": "slug", "r02": "double", "r03": "first", "r04": "missing",
            "r05": "gross", "e01": "connect", "e02": "run", "e03": "run",
            "e04": "save", "e05": "run",
        }[task["id"]]
        with (root / "app.py").open("a") as f:
            f.write(f"\ndef {symbol}(*args): return None\n")
    if time.monotonic() >= deadline:
        raise Stop("timeout")
    event("complete")


def trial(task, mode, limits, ledger, index, image=None, grader=None, scenario=None):
    meter, trace = Meter(limits, ledger), []
    reason = "completed"
    with tempfile.TemporaryDirectory(prefix="h10-") as tmp:
        root = Path(tmp)
        materialize(task, root)
        if scenario:
            from trajectories import VERIFY, harness_unsupported
            from public_checks import PUBLIC
            import textwrap
            public = ("import json, unittest\nfrom pathlib import Path\nimport app as a\n"
                      "def answer(): return json.loads(Path('answer.json').read_text())\n"
                      "class Smoke(unittest.TestCase):\n    def test_contract(self):\n" +
                      textwrap.indent(PUBLIC[task["id"]], "        ") + "\n")
            (root / "test_public.py").write_text(public)
            write_json(root / ".devcode.json", {"verification": {"test_command": VERIFY}})
        before = snapshot(root)
        start = time.monotonic()
        try:
            if image:
                from container_adapter import run_adapter
                run_adapter(task, root, image, meter, trace, Stop, scenario, mode)
            else:
                scripted(task, root, mode, meter, trace)
        except Stop as e:
            reason = str(e)
        except KeyboardInterrupt:
            reason = "interrupted"
        except OSError:
            reason = "tool_error"
        elapsed = time.monotonic() - start
        after = snapshot(root)
        changed = sorted(k for k in before.keys() | after.keys() if before.get(k) != after.get(k))
        unrelated = sorted(set(changed) - set(task["allowed"]))
        # Do not execute unexpected links or run grading on incomplete trials.
        unsafe = any(v.startswith("symlink:") or v in ("oversize", "special") for v in after.values())
        accepted = regression = False
        if not unsafe:
            accepted = check(root, ACCEPT[task["id"]], limits.seconds, grader)
            regression = check(root, REGRESSION[task["id"]], limits.seconds, grader)
        failures = []
        if reason != "completed":
            failures.append(reason)
        else:
            if unsafe:
                failures.append("unsafe_output")
            if not accepted:
                failures.append("acceptance")
            if not regression:
                failures.append("regression")
            if unrelated:
                failures.append("unrelated")
        harness_result = next((e for e in trace if e["event"] == "harness_result"), None)
        if scenario and reason == "completed" and (
                not harness_result or harness_result["exit_code"] != 0 or not harness_result["declared"]):
            failures.append("harness_failure")
        recoveries, failed_tool = 0, False
        for event in trace:
            if event["event"] == "tool":
                recoveries += int(failed_tool)
                failed_tool = not event["ok"]
            elif event["event"] == "request" and event.get("retry"):
                recoveries += 1
                failed_tool = False
        grade = dict(task=task["id"], category=task["category"], trial=index, harness=mode,
                     reason=reason, success=not failures, failures=failures,
                     output_hash=digest(json.dumps(after, sort_keys=True).encode()),
                     acceptance=accepted, regression=regression, changed=changed,
                     unrelated=unrelated, false_completion=reason == "completed" and bool(failures)
                     and (not scenario or bool(harness_result and harness_result["declared"])),
                     recovery_attempts=recoveries, retries=meter.retries,
                     tool_calls=sum(e["event"] == "tool" for e in trace),
                     requests=meter.requests, input_tokens=meter.input, output_tokens=meter.output,
                     cost_nusd=meter.spent, duration_ms=round(elapsed * 1000, 3))
        if scenario:
            tool_events = [e for e in trace if e["event"] == "tool"]
            grade.update(scenario=scenario, comparison=f"{mode}/{scenario}", harness_result=harness_result,
                         serialized_request_tokens=sum(e.get("serialized_tokens", 0) for e in trace),
                         serialized_requests=sum("serialized_tokens" in e for e in trace),
                         gate_nudges=sum(e.get("nudge") in ("workspace", "verification", "tasks") for e in trace),
                         rejected_mutations=sum(not e["ok"] and (e.get("operation") == "write" or e.get("name") in
                                                ("write_file", "edit_file", "write", "edit")) for e in tool_events),
                         failed_tools=sum(not e["ok"] for e in tool_events),
                         verification_calls=sum(e["event"] == "verification" or
                                                (e["event"] == "tool" and e.get("verification") is True) for e in trace),
                         verification_successes=sum((e["event"] == "verification" or
                                                    (e["event"] == "tool" and e.get("verification") is True))
                                                    and e["ok"] for e in trace),
                         unsupported=harness_unsupported(mode, scenario))
            if grade["unsupported"]:
                outcome = "unsupported"
            elif grade["rejected_mutations"]:
                outcome = "prevented"
            elif grade["false_completion"]:
                outcome = "escaped"
            elif reason != "completed" or not harness_result or harness_result["exit_code"]:
                outcome = "blocked"
            elif grade["success"] and scenario in ("malformed", "recovery"):
                outcome = "recovered"
            elif grade["success"]:
                outcome = "passed"
            else:
                outcome = "failed"
            grade["observed_outcome"] = outcome
    return grade, trace


def percentile(values, p):
    import math
    return sorted(values)[max(0, math.ceil(len(values) * p) - 1)] if values else None


def summarize(grades):
    from statistics import median
    out = {}
    for harness in sorted({g.get("comparison", g["harness"]) for g in grades}):
        rows = [g for g in grades if g.get("comparison", g["harness"]) == harness]
        solved = sum(g["success"] for g in rows)
        costs = sum(g["cost_nusd"] for g in rows)
        tokens = sum(g["input_tokens"] + g["output_tokens"] for g in rows)
        categories = {}
        outcomes = {}
        for g in rows:
            for failure in g["failures"]:
                categories[failure] = categories.get(failure, 0) + 1
            if "observed_outcome" in g:
                outcome = g["observed_outcome"]
                outcomes[outcome] = outcomes.get(outcome, 0) + 1
        by_task = {}
        for g in rows:
            by_task.setdefault(g["task"], []).append(g)
        durations = [g["duration_ms"] for g in rows]
        out[harness] = dict(trials=len(rows), solved=solved, success_rate=solved / len(rows),
                            usd_per_success=costs / NANO / solved if solved else None,
                            tokens_per_success=tokens / solved if solved else None,
                            median_ms=median(durations), p95_ms=percentile(durations, .95),
                            verification_failures=sum(g["reason"] == "completed" and
                                                      (not g["acceptance"] or not g["regression"]) for g in rows),
                            false_completions=sum(g["false_completion"] for g in rows),
                            tool_calls=sum(g["tool_calls"] for g in rows),
                            tool_calls_per_success=sum(g["tool_calls"] for g in rows) / solved if solved else None,
                            requests=sum(g["requests"] for g in rows),
                            serialized_request_tokens=sum(g.get("serialized_request_tokens", 0) for g in rows),
                            serialized_requests=sum(g.get("serialized_requests", 0) for g in rows),
                            verification_calls=sum(g.get("verification_calls", 0) for g in rows),
                            verification_successes=sum(g.get("verification_successes", 0) for g in rows),
                            verified_completions=sum(bool((g.get("harness_result") or {}).get("verified"))
                                                     for g in rows),
                            gate_nudges=sum(g.get("gate_nudges", 0) for g in rows),
                            rejected_mutations=sum(g.get("rejected_mutations", 0) for g in rows),
                            failed_tools=sum(g.get("failed_tools", 0) for g in rows),
                            observed_outcomes=outcomes,
                            input_tokens=sum(g["input_tokens"] for g in rows),
                            output_tokens=sum(g["output_tokens"] for g in rows),
                            recovery_attempts=sum(g["recovery_attempts"] for g in rows),
                            failure_categories=categories,
                            task_trial_agreement=sum(len({g["success"] for g in v}) == 1 for v in by_task.values()) / len(by_task),
                            task_output_agreement=sum(len({g["output_hash"] for g in v}) == 1 for v in by_task.values()) / len(by_task),
                            task_results={k: dict(solved=sum(g["success"] for g in v), trials=len(v))
                                          for k, v in sorted(by_task.items())})
    return out


def report(output, grades):
    summary = summarize(grades)
    write_json(output / "summary.json", summary)
    lines = ["# H10 offline comparison", "", "Scripted simulation; prices and usage are simulated.", "",
             "| Adapter | Success | USD / solved | Tokens / solved | Median ms | p95 ms | Failures |",
             "|---|---:|---:|---:|---:|---:|---|"]
    for name, s in summary.items():
        usd = f"{s['usd_per_success']:.6f}" if s["usd_per_success"] is not None else "—"
        tok = f"{s['tokens_per_success']:.1f}" if s["tokens_per_success"] is not None else "—"
        lines.append(f"| {name} | {s['solved']}/{s['trials']} | {usd} | {tok} | {s['median_ms']} | {s['p95_ms']} | {s['failure_categories']} |")
    lines.extend(["", "| Adapter | Verification failures | False completions | Tools / solved | Recoveries | Pass agreement | Output agreement |",
                  "|---|---:|---:|---:|---:|---:|---:|"])
    for name, s in summary.items():
        tools = f"{s['tool_calls_per_success']:.2f}" if s["tool_calls_per_success"] is not None else "—"
        lines.append(f"| {name} | {s['verification_failures']} | {s['false_completions']} | {tools} | "
                     f"{s['recovery_attempts']} | {s['task_trial_agreement']:.1%} | {s['task_output_agreement']:.1%} |")
    lines.extend(["", "| Adapter | Serialized request tokens | Verification calls | Successful verification calls | Harness verified |",
                  "|---|---:|---:|---:|---:|"])
    for name, s in summary.items():
        lines.append(f"| {name} | {s['serialized_request_tokens']} | {s['verification_calls']} | "
                     f"{s['verification_successes']} | {s['verified_completions']} |")
    lines.extend(["", "| Adapter | Gate nudges | Rejected mutations | Failed tools | Observed outcomes |",
                  "|---|---:|---:|---:|---|"])
    for name, s in summary.items():
        lines.append(f"| {name} | {s['gate_nudges']} | {s['rejected_mutations']} | {s['failed_tools']} | {s['observed_outcomes']} |")
    lines.extend(["", "Per trial verification, scope, recovery and completion details: `grades/`.",
                  "Task trial agreement and other aggregates: `summary.json`."])
    (output / "summary.md").write_text("\n".join(lines) + "\n")


MODES = ("correct", "wrong", "false", "unrelated", "regression", "retry", "interrupted")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new output directory")
    parser.add_argument("--harness", choices=MODES, action="append")
    parser.add_argument("--trials", type=int, default=3)
    parser.add_argument("--max-usd", default="20", help="suite cap in simulated USD")
    parser.add_argument("--task-usd", default="1")
    parser.add_argument("--requests", type=int, default=25)
    parser.add_argument("--input-tokens", type=int, default=100_000)
    parser.add_argument("--output-tokens", type=int, default=20_000)
    parser.add_argument("--total-tokens", type=int, default=120_000)
    parser.add_argument("--seconds", type=float, default=300)
    parser.add_argument("--retries", type=int, default=2)
    parser.add_argument("--container-adapter", action="append", default=[], metavar="NAME=IMAGE_ID",
                        help="local offline adapter image; requires --grader-image")
    parser.add_argument("--grader-image", help="local Python image ID for isolated grading")
    from trajectories import SCENARIOS
    parser.add_argument("--trajectory", choices=SCENARIOS, action="append",
                        help="real harness trajectory; requires container adapters")
    parser.add_argument("--task", choices=[t["id"] for t in TASKS], action="append",
                        help="select tasks for a focused run")
    args = parser.parse_args()
    try:
        def usd(value):
            n = Decimal(value) * NANO
            if not n.is_finite() or n < 0 or n != n.to_integral_value():
                raise ValueError("USD must be nonnegative with at most 9 decimals")
            return int(n)
        limits = Limits(args.requests, args.input_tokens, args.output_tokens, args.total_tokens,
                        args.seconds, args.retries, usd(args.task_usd), usd(args.max_usd))
        limits.validate()
        if args.trials < 1 or len(set(args.harness or [])) != len(args.harness or []):
            raise ValueError("trials must be positive and adapters unique")
        from container_adapter import image_id
        adapters = {}
        for entry in args.container_adapter:
            name, sep, image = entry.partition("=")
            if not sep or not name.isidentifier() or name in MODES or name in adapters or not image_id(image):
                raise ValueError("adapter must have a unique identifier and pinned sha256 image ID")
            adapters[name] = image
        if adapters and not image_id(args.grader_image or ""):
            raise ValueError("container adapters require a pinned --grader-image")
        if args.grader_image and not adapters:
            raise ValueError("--grader-image requires a container adapter")
        if adapters and args.harness:
            raise ValueError("run container adapters separately from local scripted modes")
        if args.trajectory and (not adapters or len(set(args.trajectory)) != len(args.trajectory)):
            raise ValueError("trajectories require container adapters and must be unique")
        if args.task and len(set(args.task)) != len(args.task):
            raise ValueError("tasks must be unique")
        if args.output.exists():
            raise ValueError("output directory already exists")
    except (ValueError, InvalidOperation) as e:
        parser.error(str(e))
    modes = list(adapters) or args.harness or ["correct", "wrong"]
    scenarios = args.trajectory or [None]
    tasks = [t for t in TASKS if not args.task or t["id"] in args.task]
    args.output.mkdir(parents=True)
    manifest = dict(version=1, mode="offline-scripted", adapters=adapters, grader_image=args.grader_image,
                    model="deterministic-script-v1", python=platform.python_version(),
                    platform=platform.platform(), limits=asdict(limits), trials=args.trials,
                    harnesses=modes, trajectories=scenarios, tasks=[t["id"] for t in tasks],
                    task_hash=digest(json.dumps(tasks, sort_keys=True).encode()),
                    files={p.name: digest(p.read_bytes()) for p in
                           [HERE / n for n in ("evaluate.py", "corpus.py", "checks.py", "scripts.py", "container_adapter.py", "trajectories.py", "public_checks.py")]})
    write_json(args.output / "manifest.json", manifest)
    ledger, grades = Ledger(), []
    status, exit_code = "completed", 0
    try:
        for mode in modes:
            for scenario in scenarios:
              for task in tasks:
                for index in range(1, args.trials + 1):
                    grade, trace = trial(task, mode, limits, ledger, index, adapters.get(mode), args.grader_image, scenario)
                    stem = Path(mode) / (scenario or "") / task["id"] / str(index)
                    write_json(args.output / "grades" / stem.with_suffix(".json"), grade)
                    path = args.output / "trials" / stem.with_suffix(".jsonl")
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text("".join(json.dumps(e, sort_keys=True) + "\n" for e in trace))
                    grades.append(grade)
                    if grade["reason"] == "suite_spend" or (
                            grade["reason"] == "interrupted" and scenario != "interrupted"):
                        status = grade["reason"]
                        exit_code = 130 if status == "interrupted" else 2
                        return exit_code
    except KeyboardInterrupt:
        status, exit_code = "interrupted", 130
    except Exception:
        status, exit_code = "error", 1
        raise
    finally:
        report(args.output, grades)
        write_json(args.output / "run-status.json", dict(status=status, completed_trials=len(grades),
                   planned_trials=len(modes) * len(scenarios) * len(tasks) * args.trials, cost_nusd=ledger.spent))
    return exit_code


if __name__ == "__main__":
    sys.exit(main())
