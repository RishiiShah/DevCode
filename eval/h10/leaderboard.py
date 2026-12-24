#!/usr/bin/env python3
"""Compare completed offline runs with identical fixtures and limits."""
import argparse
from collections import Counter, defaultdict
import json
import math
from pathlib import Path
from statistics import median


def load(paths):
    rows = []
    baseline = None
    seen = set()
    harness_images = {}
    for root in paths:
        manifest = json.loads((root / "manifest.json").read_text())
        status = json.loads((root / "run-status.json").read_text())
        if status["status"] != "completed" or status["completed_trials"] != status["planned_trials"]:
            raise ValueError(f"incomplete run {root}")
        comparable = {k: manifest[k] for k in ("files", "grader_image", "limits", "model", "task_hash",
                                               "tasks", "trials")}
        for harness, image in manifest["adapters"].items():
            if harness_images.setdefault(harness, image) != image:
                raise ValueError(f"image changed for {harness}")
        if baseline is not None and comparable != baseline:
            raise ValueError("incomparable manifests")
        baseline = comparable
        count = 0
        for path in sorted((root / "grades").rglob("*.json")):
            row = json.loads(path.read_text())
            key = row["harness"], row["scenario"], row["task"], row["trial"]
            if key in seen:
                raise ValueError(f"duplicate trial {key}")
            seen.add(key)
            rows.append(row)
            count += 1
        if count != status["planned_trials"]:
            raise ValueError(f"missing grades in {root}")
    coverage = defaultdict(set)
    for harness, scenario, task, trial in seen:
        coverage[harness].add((scenario, task, trial))
    if len({frozenset(v) for v in coverage.values()}) != 1:
        raise ValueError("harness coverage differs")
    return rows


def metrics(rows):
    supported = [r for r in rows if not r.get("unsupported")]
    if not supported:
        return dict(unsupported=len(rows))
    successes = sum(r["success"] for r in supported)
    latency = sorted(r["duration_ms"] for r in supported)
    by_task = defaultdict(list)
    for r in supported:
        by_task[r["task"]].append(r["success"])
    recovery = [r for r in supported if r["scenario"] == "recovery" or r.get("failed_tools", 0)
                or r["verification_calls"] > r["verification_successes"]]
    return dict(trials=len(supported), successes=successes, unsupported=len(rows) - len(supported),
                false_completions=sum(r["false_completion"] for r in supported),
                unrelated_files=sum(len(r["unrelated"]) for r in supported),
                verification_calls=sum(r["verification_calls"] for r in supported),
                verification_successes=sum(r["verification_successes"] for r in supported),
                verified_completions=sum(bool((r.get("harness_result") or {}).get("verified")) for r in supported),
                recovery_attempts=sum(r["recovery_attempts"] for r in supported),
                recovery_successes=sum(r["success"] for r in recovery), recovery_trials=len(recovery),
                wire_tokens=sum(r["serialized_request_tokens"] for r in supported),
                requests=sum(r["requests"] for r in supported),
                tool_calls=sum(r["tool_calls"] for r in supported),
                simulated_nusd_per_success=sum(r["cost_nusd"] for r in supported) / successes if successes else None,
                wire_tokens_per_success=sum(r["serialized_request_tokens"] for r in supported) / successes if successes else None,
                median_ms=median(latency), p95_ms=latency[math.ceil(.95 * len(latency)) - 1],
                trial_agreement=sum(len(set(v)) == 1 for v in by_task.values()) / len(by_task),
                failures=dict(Counter(f for r in supported for f in r["failures"])))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--corpus", type=Path, action="append", required=True)
    parser.add_argument("--adversarial", type=Path, action="append", required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    result = {}
    images = {}
    for label, paths in (("corpus", args.corpus), ("adversarial", args.adversarial)):
        for path in paths:
            for harness, image in json.loads((path / "manifest.json").read_text())["adapters"].items():
                if images.setdefault(harness, image) != image:
                    raise ValueError(f"image changed for {harness}")
        grouped = defaultdict(list)
        for row in load(paths):
            grouped[(row["scenario"], row["harness"])].append(row)
        result[label] = {scenario: {h: metrics(rows) for (s, h), rows in grouped.items() if s == scenario}
                         for scenario in sorted({s for s, _ in grouped})}
    args.output.mkdir(parents=True, exist_ok=False)
    (args.output / "leaderboard.json").write_text(json.dumps(dict(images=images, **result), indent=2, sort_keys=True) + "\n")
    lines = ["# Seven harness offline leaderboard", "",
             "Fixed scripted responses. Wire tokens use cl100k_base on serialized HTTP bodies.",
             "USD is simulated. Latency includes bridge startup and cleanup, excludes grading.",
             "Aider counts net edited files as tool calls. Unsupported trajectories are excluded.", "",
             "Pinned bridge images", "", *[f"- {h} `{image}`" for h, image in sorted(images.items())], ""]
    for cohort, scenarios in result.items():
        for scenario, harnesses in scenarios.items():
            lines += [f"## {cohort} / {scenario}", "",
                      "| Harness | Success | False | Unrelated | Verify pass/calls | Verified | Recovery | Wire tok/success | Simulated USD/success | Requests | Tools | Median/p95 ms | Agreement | Failures |",
                      "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|"]
            def rank(item):
                m = item[1]
                return (-m.get("successes", -1) / m.get("trials", 1), m.get("false_completions", 0),
                        m.get("unrelated_files", 0), m.get("wire_tokens_per_success") or float("inf"))
            for h, m in sorted(harnesses.items(), key=rank):
                if "trials" not in m:
                    lines.append(f"| {h} | unsupported ({m['unsupported']}) |" + " |" * 12)
                    continue
                tokens = round(m["wire_tokens_per_success"]) if m["wire_tokens_per_success"] is not None else "—"
                cost = f"{m['simulated_nusd_per_success'] / 1e9:.6f}" if m["simulated_nusd_per_success"] is not None else "—"
                lines.append(f"| {h} | {m['successes']}/{m['trials']} | {m['false_completions']} | "
                             f"{m['unrelated_files']} | {m['verification_successes']}/{m['verification_calls']} | "
                             f"{m['verified_completions']} | {m['recovery_successes']}/{m['recovery_trials']} | {tokens} | {cost} | "
                             f"{m['requests']} | {m['tool_calls']} | {m['median_ms']}/{m['p95_ms']} | "
                             f"{m['trial_agreement']:.0%} | {m['failures']} |")
            lines.append("")
    (args.output / "leaderboard.md").write_text("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
