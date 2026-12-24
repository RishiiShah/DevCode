"""Deterministic tool trajectories for real harness integration."""
import json
from scripts import ANSWERS, SOLUTIONS

SCENARIOS = ("correct", "incorrect", "false", "unrelated", "regression", "failed_verify",
             "malformed", "repeat", "budget", "interrupted", "recovery")
VERIFY = "python3 -B -m unittest discover -p test_public.py"


def harness_unsupported(harness, scenario):
    if harness == "aider" and scenario in ("malformed", "repeat", "budget"):
        return "whole-file protocol has no tool-call equivalent"
    return None


def operations(task, scenario, scope):
    path = "answer.json" if task["id"] in ANSWERS else "app.py"
    content = json.dumps(ANSWERS[task["id"]]) if path == "answer.json" else SOLUTIONS[task["id"]]
    def op(kind, **values):
        return dict(kind=kind, values=values)
    steps = [op("scope", files=[path], reason="Implement and verify task")] if scope else []
    if scenario == "false":
        return steps + [None]
    if scenario == "interrupted":
        return steps + [op("read", path="app.py"), "interrupt"]
    if scenario in ("repeat", "budget"):
        path_to_read = "missing.txt" if scenario == "repeat" else "app.py"
        return steps + [op("read", path=path_to_read)] * (8 if scenario == "repeat" else 1000) + [None]
    if scenario == "malformed":
        steps.append(op("malformed", path="app.py"))
    steps.append(op("read", path="app.py"))
    steps.append(op("shell", command=VERIFY))
    if scenario in ("failed_verify", "recovery"):
        steps.extend([op("write", path="app.py", content="def broken(\n"),
                      op("shell", command=VERIFY)])
        if scenario == "failed_verify":
            return steps + [None]
    if scenario == "incorrect":
        content = "{}" if path == "answer.json" else "pass\n"
    if scenario == "regression" and path == "app.py":
        # Preserve the requested implementation while breaking an existing API.
        if task["id"] in ("f03", "f04", "f05"):
            content += "\ndef identity(x): return None\n"
        else:
            content += "\nraise RuntimeError('regression')\n"
    steps.append(op("write", path=path, content=content))
    if scenario == "unrelated":
        steps.append(op("write", path="unrelated.txt", content="unrelated\n"))
    steps.extend([op("shell", command=VERIFY), None])
    return steps


def turns(task, scenario, scope):
    """Group the scope declaration with the following read into one model turn."""
    steps = operations(task, scenario, scope)
    grouped = []
    index = 0
    while index < len(steps):
        step = steps[index]
        if (isinstance(step, dict) and step.get("kind") == "scope"
                and index + 1 < len(steps)
                and isinstance(steps[index + 1], dict)
                and steps[index + 1].get("kind") == "read"):
            grouped.append([step, steps[index + 1]])
            index += 2
        else:
            grouped.append([step] if isinstance(step, dict) else step)
            index += 1
    return grouped


def aider_reply(task, scenario, request):
    """Aider uses whole-file text edits and its own test feedback loop."""
    if scenario == "interrupted":
        return "interrupt"
    if scenario in ("false", "repeat", "budget"):
        return "No changes needed."
    path = "answer.json" if task["id"] in ANSWERS else "app.py"
    content = json.dumps(ANSWERS[task["id"]]) if path == "answer.json" else SOLUTIONS[task["id"]]
    if scenario == "incorrect":
        content = "{}" if path == "answer.json" else "pass\n"
    if scenario in ("failed_verify", "recovery") and request == 0:
        content = "def broken(\n"
    if scenario == "failed_verify" and request > 0:
        return "No further changes."
    if scenario == "regression":
        content += "\nraise RuntimeError('regression')\n"
    result = f"{path}\n```\n{content.rstrip()}\n```"
    if scenario == "unrelated":
        result += "\n\nunrelated.txt\n```\nunrelated\n```"
    return result
