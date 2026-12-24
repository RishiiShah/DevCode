#!/usr/bin/env python3
"""Collect completed H10 runs into a compact, reviewable evidence directory."""
import argparse
import hashlib
import json
import math
from pathlib import Path
from statistics import median
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--run", action="append", required=True, metavar="NAME=PATH")
    args = parser.parse_args()
    runs = {}
    for entry in args.run:
        name, sep, path = entry.partition("=")
        if not sep or not name or name in runs:
            parser.error("runs require unique names and paths")
        root = Path(path)
        status = json.loads((root / "run-status.json").read_text())
        if status["status"] != "completed" or status["completed_trials"] != status["planned_trials"]:
            parser.error(f"{name} is incomplete")
        runs[name] = root
    args.output.mkdir(parents=True, exist_ok=False)
    metadata = {}
    lines = ["# Offline harness comparison", "",
             "Production CLIs with deterministic provider responses. Latency includes bridge startup and cleanup and excludes grading.",
             "Serialized request tokens use cl100k_base on the actual HTTP request body. USD and budget tokens are simulated.",
             ""]
    with (args.output / "trials.jsonl").open("w") as out:
        for name, root in runs.items():
            manifest = json.loads((root / "manifest.json").read_text())
            status = json.loads((root / "run-status.json").read_text())
            summary = json.loads((root / "summary.json").read_text())
            grades = []
            for p in sorted((root / "grades").rglob("*.json")):
                rel = p.relative_to(root / "grades")
                trace_path = root / "trials" / rel.with_suffix(".jsonl")
                trace = [json.loads(line) for line in trace_path.read_text().splitlines()]
                grades.append((json.loads(p.read_text()), trace))
            latency = {}
            for adapter in summary:
                values = sorted(t[-1]["elapsed_ms"] for g, t in grades if t and g.get("comparison") == adapter)
                latency[adapter] = dict(median_ms=median(values), p95_ms=values[math.ceil(.95 * len(values)) - 1]) if values else None
            metadata[name] = dict(manifest=manifest, status=status, summary=summary, bridge_latency=latency)
            lines.extend([f"## {name}", "",
                          "| Harness and trajectory | Success | False completions | Unrelated files | Wire tokens | Requests | Tools | Verification successes | Bridge median ms | Bridge p95 ms | Total median ms | Total p95 ms | Outcomes |",
                          "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|"])
            for adapter, s in sorted(summary.items()):
                unrelated = sum(len(g["unrelated"]) for g, _ in grades if g.get("comparison") == adapter)
                bridge = latency[adapter] or dict(median_ms=None, p95_ms=None)
                lines.append(f"| {adapter} | {s['solved']}/{s['trials']} | {s['false_completions']} | "
                             f"{unrelated} | {s['serialized_request_tokens']} | {s['serialized_requests']} | {s['tool_calls']} | {s['verification_successes']} | "
                             f"{bridge['median_ms']} | {bridge['p95_ms']} | "
                             f"{s['median_ms']} | {s['p95_ms']} | {s['observed_outcomes']} |")
            lines.append("")
            for grade, trace in grades:
                out.write(json.dumps(dict(run=name, grade=grade, trace=trace),
                                     sort_keys=True) + "\n")
    root = Path(__file__).resolve().parents[2]
    sources = sorted([root / "Cargo.toml", root / "Cargo.lock",
                      *root.glob("src/**/*.rs"), *root.glob("eval/h10/*.py"),
                      root / "eval/h10/Dockerfile.real", root / "docs/research/peer_wire.py"])
    hashes = {p.relative_to(root).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest() for p in sources}
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
    metadata["_sources_at_collection"] = dict(git_head=revision, sha256=hashes)
    (args.output / "runs.json").write_text(json.dumps(metadata, indent=2, sort_keys=True) + "\n")
    (args.output / "comparison.md").write_text("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
