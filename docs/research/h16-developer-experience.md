# H16 developer experience

## Verification setup

Interactive `/init` uses root project markers to propose a test command in a new configuration.
Root Makefile test targets take precedence, followed by Cargo, package scripts, Go, Maven, Gradle and Python test configuration.
Python unittest discovery requires evidence in `tests/`.
Discovery does not execute commands, traverse arbitrary subprojects or override existing configuration.
Review generated settings before approving commands.
For a monorepo without a root test target, configure `verification.test_command` explicitly.

Verification rejection now shows the exact configured command for missing, stale and failed runs.
Without configuration, guidance offers a detected command for review or requests explicit setup.
Test-integrity and policy failures retain their original explanations.
The TUI preserves corrective guidance in the completion summary.

## TUI review

| Area | DevCode evidence | Peer comparison |
|---|---|---|
| Conversation and streaming | Wrapped transcript, code fences, pinned scrolling and stream coalescing have rendering tests. | Pi exposes compact startup help. OpenCode displays a compact prompt and mode. Interactive visual parity remains unmeasured. |
| Tools and approvals | Tool cards collapse reads, show outcomes and provide scrollable numbered diffs before approval. | Existing OpenCode and Pi research records diff previews. DevCode retains explicit approval and policy boundaries. |
| Navigation and context | Help, keyboard handling, resume, context estimates and token status have tests. | Codex help exposes resume and fork. Pi exposes continue, resume and fork. OpenCode exposes session and fork options. |
| Recovery and onboarding | Missing-key messages link to connection setup. Verification guidance remains visible. Welcome now shows `/connect` and `/init`. | Claude Code's disconnected startup reported a connection failure. Pi reported missing models with login guidance. OpenCode displayed a provider connection tip. |

Peer help and startup screens were inspected with the existing `devcode-peer-bench:1` image, no network and disposable storage.
Codex entered terminal negotiation without a readable screen in the limited PTY probe.
Claude Code could not connect in the disconnected environment.
No live prompts, comparative human usability study or model-quality measurement occurred.
Existing [session research](sessions-tui.md) and [streaming evidence](streaming-runtime.md) cover additional mechanisms.

## Repository compatibility

`tests/h16_repository_compat.rs` exercises discovery, generated configuration, search, ignore rules, snapshot rollback and plain startup in six disposable Git repositories.
Fixtures represent Rust, Python, TypeScript, Go, Java and a mixed monorepo.
The existing DevCode checkout also exercises discovery and scoped search.
These fixtures are representative examples, not full upstream projects or language-toolchain test runs.
Startup timings include process launch and two local commands, with cold-start and host-load effects.
One run measured 5.7–6.5 ms for subsequent fixture launches and 396 ms for the first launch.
These single observations do not establish a performance ranking.
Run `cargo test --test h16_repository_compat -- --nocapture` for current timings.

`tests/h16_discovery.rs` covers unsupported markers, placeholder scripts, package managers, wrappers, aggregate targets, symlinks and explicit-command guidance.
The TUI regression lives in `src/tui/app.rs`.

## Verification

Native macOS ARM64 formatting, Clippy and the full Rust suite passed with 750 passed and 6 ignored.
All 14 offline Python tests passed.
`git diff --check` passed.

## Release decisions

Apache-2.0 remains subject to owner licensing review.
Proposed initial distribution is GitHub Releases for macOS ARM64 and Linux ARM64 at `v0.1.0-beta.1`.
Windows preview requires native verification, Homebrew requires signed-release verification, and wheels remain deferred pending bundled-library clearance.
Signing custody remains an owner-controlled offline decision.
H17 must resolve notices, native checks, hosted provenance, signing custody, commit-group review and final approval.
No license selection, publication, production signing or live evaluation occurred.
