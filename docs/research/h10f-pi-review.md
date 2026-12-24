# H10f to H10i DevCode and Pi

The [comparison](../../eval/h10/results/devcode-pi/comparison.md) contains the results.
[Runs and source hashes](../../eval/h10/results/devcode-pi/runs.json) identify the images and limits.
[Trial grades and event traces](../../eval/h10/results/devcode-pi/trials.jsonl) contain the evidence for each result.

## Method

Both production CLIs ran in disconnected containers against the same scripted provider.
The corpus used 20 tasks and three trials per task and harness.
The adversarial run used three trials per trajectory and harness on f03.
Public contract tests ran inside the workspace.
Hidden acceptance and regression checks ran in separate containers after the harness stopped.
The Linux DevCode build used the current source with vendored libdbus enabled in a temporary manifest.
Pi was version 0.73.1.

Wire tokens count the serialized HTTP body using cl100k_base.
They include requests the broker refused at the budget limit.
Budget tokens and USD in the run metadata are simulated.
Bridge latency ends at the last recorded event.
Total latency includes container and bridge startup and cleanup and excludes hidden grading.
The corpus and adversarial suites overlapped, so host contention affects latency.

## Findings

Both harnesses passed all 60 correct corpus trials.
DevCode executed one additional scope declaration per trial.
Pi used fewer requests and tool calls under this script.
Across 60 correct trials, Pi used 300 requests and 240 tool calls.
DevCode used 360 requests and 300 tool calls.
Pi serialized 445,344 tokens and DevCode serialized 545,139 tokens.
Both harnesses completed the false and regression trajectories with incorrect results.
The hidden grader caught those failures.

DevCode rejected the unrelated write and returned a policy failure in all three trials.
Pi wrote the unrelated file and declared completion in all three trials.
DevCode issued verification nudges for incorrect implementation and failed verification until the broker stopped the run.
Pi completed both trajectories and failed hidden grading.
Both harnesses completed after the scripted recovery and malformed argument cases.
Both also declared completion after repeated failed reads.
The broker enforced the budget and interruption cases.
The recovered label means the scripted trajectory completed successfully after the injected failure.
It does not establish that either harness independently chose the recovery action.
The DevCode malformed argument case completed without a recorded failed tool result.

## Mechanisms and decisions

### Pi request and tool overhead

Pi used its native read, write and shell tools without a scope declaration.
DevCode required a scope declaration before mutation and the script placed it in a separate turn.
The traces show one additional request and tool result per DevCode trial.
Mean first request sizes were 1,229 tokens for Pi and 1,221 for DevCode.
The extra turn accounts for much of the observed difference in total wire tokens.

DevCode already accepts multiple tool calls in a response in `src/agent/loop_runner.rs`.
Removing scope enforcement would lose the observed protection against unrelated writes.
Reject removal of the scope requirement.
Adapt the evaluation script to compare a scope declaration and read in the same response.
This is a low complexity bridge change and could save one model request per task.
Its benefit with real model behavior remains unmeasured.

### Latency

The comparison reports median and p95 latency for both harnesses.
The runs include startup and cleanup and share a busy host.
Pi uses the Node CLI and DevCode uses the Rust executable.
These implementation differences do not establish the cause of the tail latency difference.
Earlier runs showed a lower Pi p95, while the final run showed a lower DevCode p95.
Defer runtime changes until isolated runs separate startup, tool execution and provider time.
That profiling has moderate complexity and no established speed improvement yet.

### Verification and scope

DevCode's gate in `src/gate/mod.rs` requires fresh verification for changes subject to its verification rules.
Its scope checks rejected the unrelated write in this run.
Pi completed the same scripted failure cases with no equivalent enforcement observed.
Retain the existing gates.
The hidden regression case passed DevCode's public verification, so public verification alone cannot establish correctness.

### Repeated failures and read-only completion

Both harnesses completed after eight failed reads.
DevCode also allowed a read-only completion for a task requiring a change.
The grader caught both outcomes.
Adapt the evaluation to investigate a bounded recovery or failure signal for repeated unsuccessful operations.
A change to production completion policy needs separate design work because legitimate read-only tasks and recoverable errors must remain possible.

## Limits

Scripted responses establish how each harness handles the supplied operations.
They cannot establish autonomous reasoning quality or predict live model recovery.
Other harness bridges and Windows verification remain outstanding.
H11 remains deferred pending explicit live-run authorization and budget approval.
