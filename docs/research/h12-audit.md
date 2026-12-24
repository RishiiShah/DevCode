# H12 production hardening

H13 added batched file-data synchronization. See [H13 evidence](h13-platform-durability.md) for current guarantees and limits.

Offline audit and regression evidence. Production architecture remains unchanged.

## Verification

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `git diff --check` passed.
- `cargo test --all-targets --no-fail-fast -- --test-threads=4` passed 739 tests across 70 targets, with 4 ignored.
- Python H10 suite passed 14 tests.
- Snapshot accounting regression passed 100 consecutive runs.
- The 1,200-file snapshot benchmark measured 161 ms cold and 7 ms incremental on this macOS host.
- The separately enabled 50K/100K search fixture passed. At 100K, warm medians ranged from 940 ms to 1,017 ms in the debug build.
- Rust commands ran offline with isolated state and build directories.

## Findings

| Severity | Classification | Evidence and disposition |
| --- | --- | --- |
| P0 | Confirmed | Concurrent snapshots could both claim the same blob. `src/manifest/blob.rs` publishes via a non-replacing hard link and counts only the publisher. `snapshot_budget_counts_unique_blob_bytes_not_duplicates` runs 100 consecutive times. Unit tests cover concurrent batches, existing blobs and failed writes. |
| P1 | Confirmed | Shell `find` execution/deletion and `rg --pre` could bypass approval. `src/approval/lexical.rs` requires approval. `m8_approval` and `m48_snapshot_override` exercise approval and rollback. |
| P1 | Confirmed | Whitespace removal could classify behavioral changes as inert. `src/gate/classifier.rs` now defaults changed text to Class A. `m32_gate_integrity` covers token and literal changes. |
| P1 | Confirmed | Dangling symlinks and state path traversal could cross boundaries. `src/guard/path.rs` and manifest validation reject these paths. `m6_tools` and `h12_reliability` cover boundaries and identifiers. |
| P1 | Confirmed | Rollback could remove nonempty directories or overwrite externally changed permissions. `src/manifest/rollback.rs` refuses these conflicts. `m3_manifest` covers both cases and legacy permission modes. |
| P1 | Confirmed | GC could remove recovery data before recording the pruning boundary. `src/manifest/gc.rs` records the boundary first and rejects corrupt metadata. `m30_gc` and `h12_reliability` cover retention and concurrent GC. |
| P1 | Confirmed | Copied manifests could be replayed under another identity. `src/manifest/record.rs` checks identity on load and rejects special files. `h12_reliability` covers copied manifests and FIFOs. |
| P1 | Confirmed | A callback error could bypass OAuth state validation. `src/auth.rs` checks state before processing errors. `m21_oauth` covers callback handling. |
| P2 | Confirmed | Sensitive environment names could escape case-sensitive filtering. `src/guard/env.rs` normalizes names. `m2_guard` covers filtering. |
| P2 | Confirmed | Unbounded file reads could exhaust tool memory. `src/tools/read.rs` and `src/tools/grep.rs` bound reads. `m6_tools` covers oversized files. |
| P1 | Confirmed | A grader subprocess could exit successfully before acceptance checks finished. `eval/h10/grade_process.py` requires a completion marker and zero exit, bounds output and terminates on timeout. Python tests cover these cases. |
| P2 | Confirmed | Image provenance was absent from the real-harness build path. `eval/h10/build_real.py` records source hashes. Python tests cover provenance generation. Historical results remain unchanged. |

## Review scope

Independent reviews covered credentials and permissions, filesystem boundaries, and recovery and agent execution.
Additional review covered verification, retrieval, evaluation isolation, dependencies and accumulated changes.
Changes to gate tests reflect stricter verification and explicit destructive-command approval.
`Cargo.toml` and `Cargo.lock` have no tracked changes.
Large TUI and loop modules remain candidates for later focused work.
No speculative restructuring or production benchmark switches were added.
The hypothesis of benchmark-specific gate dispatch was rejected for the reviewed gate, approval, manifest and loop paths.
Source inspection found no H10 fixture selection in those paths.

## Remaining limits

- Unverified: hostile concurrent symlink replacement and rollback races between preflight and write require stronger filesystem coordination.
- Unverified: native Windows permissions, locking and recovery remain H13 work.
- H12 batched blobs lacked file-data synchronization. H13 added it before publication. Actual power-loss behavior remains untested.
- Incremental snapshots reuse existing blob names. Integrity is checked when blobs are read for recovery, and external corruption can remain undetected until then.
- The grader marker protects against premature exit. Hostile code running in the grader process can still inspect or alter that process.
- Inert documentation changes currently require Class A verification. PRD Gate 5 exemption remains unimplemented pending a reliable impact verifier.
- Offline scripted checks do not establish autonomous reasoning quality.
- File-size limits exercise write failure without exhausting the host disk. Actual ENOSPC and power-loss testing remain open.
