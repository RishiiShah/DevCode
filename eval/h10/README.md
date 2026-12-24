# H10 offline evaluation

Python 3 standard library only. No provider client or live model calls.

## Run

From repository root:

```sh
python3 -B -m unittest discover -s eval/h10 -p 'test_*.py' -v
python3 -B eval/h10/evaluate.py --output /tmp/h10-example
python3 -B eval/h10/evaluate.py --output /tmp/h10-failures --trials 1 --harness false --harness unrelated --harness regression --harness retry
python3 -B eval/h10/evaluate.py --output /tmp/h10-budget --max-usd 0
```

Output directory must be new.
Default: 3 trials per task and adapter; `correct` and `wrong` are scripted simulations.
Other modes: `false`, `unrelated`, `regression`, `retry`, `interrupted`.
Task limits abort that trial; suite spend exhaustion or interruption stops the suite with nonzero status.
Each run writes `manifest.json`, `run-status.json`, `trials/` JSONL, `grades/` JSON, `summary.json` and `summary.md`.
Check run status and planned coverage before comparing summaries.

## Corpus and scoring

`corpus.py` contains 20 content pinned tasks and their public files.
Each trial gets a fresh directory; only those files and the prompt go to the adapter.
`checks.py` contains independent acceptance and regression checks; `scripts.py` contains scripted model responses.
Checks run after the adapter exits, outside the agent workspace.
Success requires acceptance, regression and allowed file scope.
A completion with any failed criterion counts as false completion.
Scope includes file content changes and links; unexpected links prevent grading.
Token and USD figures include failed trials in the numerator of cost per success.
Zero successes yield null cost and tokens per success.
Latency excludes grading; p95 uses nearest rank.
Trial agreement measures the fraction of tasks with identical pass outcomes across trials.
Output agreement compares workspace fingerprints across trials.
Recovery counts follow failed tool calls or explicit request retries.
Tool counts from container adapters are reported by their bridge; request counts and scripted usage are broker measured.

## Limits

Default limits: 25 requests, 100,000 input tokens, 20,000 output tokens, 120,000 combined tokens, 300 seconds, 2 retries, USD 1 per task and USD 20 per suite.
Prices are simulated integer nanodollars per token: 2,000 input and 8,000 output.
Each scripted request has a binding quote of 100 input and 40 output tokens.
The broker checks limits before returning each response; unknown usage and invalid prices fail closed.
CLI flags can tighten or change limits; see `--help`.
No live pricing or provider usage is inferred from estimates.

## Disconnected container adapters

Supply local image IDs (full `sha256:` IDs), never tags.
Adapter image must expose `/h10-adapter`; grader image must provide `python3`.
Example:

```sh
python3 -B eval/h10/evaluate.py --output /tmp/h10-containers \
  --container-adapter devcode=sha256:<64-hex-image-id> \
  --container-adapter peer=sha256:<64-hex-image-id> \
  --grader-image sha256:<64-hex-python-image-id>
```

The runner uses `--pull never`, `--network none`, a read only root, dropped capabilities, resource limits and the host UID/GID.
Only the disposable workspace is mounted; grading uses a separate container with a read only workspace.
Use trusted local images without credentials or hidden checks.
The included Dockerfile builds a reference bridge from a locally available Python image; build only with an existing local base and network disabled.
No image is downloaded by the runner.

Bridge protocol: newline delimited JSON over stdin/stdout.
Runner sends `{"type":"task","prompt":"..."}`.
Bridge sends `{"type":"request"}` or `{"type":"request","retry":true}`; broker returns `{"type":"response","tool_calls":[{"name":"read_file","arguments":{"path":"app.py"}}],"text":null}`.
Subsequent scripted response writes the solution; final response has empty tool calls and text `done`.
Bridge dispatches calls through its harness, emits `{"type":"tool","ok":true}` per call and `{"type":"complete"}` when done.
Keep stdout for protocol only; messages are limited to 64 KiB.
`reference_adapter.py` demonstrates dispatch without a production harness.
A real harness needs its own bridge and compatible tool mapping.

All adapters currently receive deterministic scripted responses.
These runs validate integration and scoring; they cannot establish comparative reasoning quality.
Live model integration, actual provider prices and Windows verification require separate work and authorization.

## Production CLI bridges

`real_bridge.py` runs DevCode, Pi, Codex, Claude Code, Gemini CLI, OpenCode or Aider inside the disconnected container.
`peer_protocol.py` serves each native wire format and reuses `docs/research/peer_wire.py` for tool mapping.
The broker supplies deterministic operations. The actual CLI dispatches tools and applies its configured permissions.
Peer CLIs use automatic approval inside the isolated container. These runs do not measure default interactive approvals.
Aider uses whole-file edits and its automatic public test command. Its tool count represents net edited files.
Aider has no equivalent malformed tool arguments, repeated tool operations or tool-request budget trajectory. Reports mark these unsupported.
OpenCode title requests are counted and charged without advancing the task script.
Gemini malformed arguments use a schema type violation. Other tool peers receive invalid JSON arguments.

Each trial receives public contract tests and a configured verification command where supported.
Hidden checks remain in the host grader and separate grading container.
Grading requires a successful exit and a completion marker emitted after the checks.
Submitted Python runs in the grader process and can inspect or alter that process.
This detects accidental early exits and simple exit-code spoofing, but does not establish hostile-code isolation.
Use a separately isolated verifier for adversarial submissions.
Wire tokens count the exact serialized HTTP body with fixed `cl100k_base`, which can differ from native model tokens.
Budget accounting uses fixed simulated usage and prices.
Tool results and gate nudges come from the CLI and provider exchange.
Verification counts track the scripted public test command and Aider test receipts.
Gemini shell commands include an exit marker because its result omits exit codes.
OpenCode uses shell exit metadata.
Scripted runs measure harness behavior under fixed trajectories and cannot establish autonomous reasoning quality.

Build using cached local Docker images and Cargo dependencies.
The build uses a temporary manifest with vendored libdbus for Linux and compiles current production source.
Repository manifest and lockfile remain untouched.

```sh
python3 -B eval/h10/build_real.py --tag devcode-h10-bridge:local
BRIDGE_IMAGE=$(docker image inspect devcode-h10-bridge:local --format '{{.Id}}')
GRADER_IMAGE=$(docker image inspect devcode-peer-bench:1 --format '{{.Id}}')
python3 -B eval/h10/evaluate.py --output /tmp/h10-real \
  --container-adapter "devcode=$BRIDGE_IMAGE" --container-adapter "pi=$BRIDGE_IMAGE" \
  --container-adapter "codex=$BRIDGE_IMAGE" --container-adapter "claude=$BRIDGE_IMAGE" \
  --container-adapter "gemini=$BRIDGE_IMAGE" --container-adapter "opencode=$BRIDGE_IMAGE" \
  --container-adapter "aider=$BRIDGE_IMAGE" --grader-image "$GRADER_IMAGE" \
  --seconds 45 --requests 12 --trajectory correct
```

Repeat with `--task f03` and one `--trajectory` flag per scenario for adversarial runs.
Scenarios are `correct`, `incorrect`, `false`, `unrelated`, `regression`, `failed_verify`, `malformed`, `repeat`, `budget`, `interrupted`, `recovery`.
The default is three trials per task and scenario.
`interrupted` stops the container during a request and grades its resulting workspace.

`collect_results.py` collects manifests, summaries, grades and redacted traces.
`leaderboard.py` validates matching manifests and coverage before comparing runs.
For split runs, repeat `--corpus` and `--adversarial` for each group.
Each harness must retain its pinned image across runs.
The reviewed results use a telemetry overlay for Gemini, OpenCode and Aider.
Image IDs and overlay provenance are recorded in the leaderboard and review.

```sh
python3 -B eval/h10/leaderboard.py --corpus /tmp/h10-real \
  --adversarial /tmp/h10-adversarial --output /tmp/h10-leaderboard
```

Reviewed results are under `results/`.
