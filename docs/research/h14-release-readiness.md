# H14 release readiness

## Decision

**Hold public release.** Local candidate verification passed. Production signing, licensing, trusted installer distribution and hosted release verification remain outstanding.
No live model calls, publishing or production signing occurred.

## Audit and changes

| Finding | Resolution |
| --- | --- |
| Upgrades discarded the previous binary | Installer retains `devcode.previous` and supports explicit rollback and uninstall. |
| Signed checksums lacked release identity | Signed manifest now includes the version. Explicit version requests reject mismatches before execution. |
| Concurrent installers could overwrite each other | Destination lock serializes installation, rollback and uninstall. Uncatchable termination can leave a stale lock. |
| Wheel and source provenance was unchecked | Release workflow attests and verifies all distribution artifacts against the tag and workflow. Hosted execution remains unverified. |
| Linux Homebrew dependencies were missing | Formula template declared D-Bus and pkgconf. The template was removed later, because the Homebrew channel is deferred. |
| Project license is undeclared | Owner decision required before public distribution. |

The installer preserves user data. It restores the previous binary without changing project state.
`latest` can accept a replayed, valid older signed manifest. Pin a tag for version integrity.
Local destination access remains a trust boundary. A process with write access can modify installed files.

## Local candidate

`dist/h14-rc/` contains a macOS ARM64 binary archive, signed manifest, disposable public key, pinned installer and target dependency inventory.
The private key was deleted with its temporary directory. Never publish this candidate.
The binary was built from the uncommitted working tree. No release provenance attestation exists for it.

- Native signed installation and CLI smoke passed.
- Disposable-key lifecycle tests passed on macOS ARM64 and Linux ARM64.
- Tests covered upgrade, rollback, uninstall, invalid signature, corrupt archive, version mismatch, interrupted installation, unsafe destination and platform guards.
- Native release binary completed one read-only task against a loopback scripted provider.
- Missing credentials returned actionable JSONL failure. Invalid provider and empty rollback reported errors.
- Source installation passed with `cargo install --locked --offline --path .`.
- `cargo fmt --check`, Clippy and full Rust suite passed. 741 passed, 6 ignored.
- All 14 Python tests passed. `git diff --check` passed.
- Dependency inventory covers normal and build Rust dependencies per release target. System libraries and license obligations require separate review.

## First-run comparison

Offline help inspection used the existing disconnected peer image. No peer authenticated or contacted a provider.
Counts below describe documented commands, with installation prerequisites already available.

| Harness | Authentication and task path | Session controls |
| --- | --- | --- |
| DevCode | `devcode auth login nim`, then `devcode --provider nim --profile ask "…"` | `-c`, `--resume`, `rollback` |
| Codex 0.177.3 | `codex login`, then `codex exec "…"` | `codex exec resume` |
| Claude Code 2.1.346 | `claude auth login`, then `claude -p "…"` | `--continue`, `--resume` |
| Pi 0.73.1 | Provider environment key, then `pi --provider NAME --model ID -p "…"` | `-c`, `--resume`, `--fork` |
| OpenCode 1.19.6 | `opencode providers login`, then `opencode run "…"` | `--continue`, `--session`, `--fork` |

DevCode adds a source build or signed install before the two user commands.
Its default NIM selection and missing-key message worked offline. A configured test command is needed to verify edits.
Model availability, actual authentication, peer installation times and live task success remain unmeasured.

## Compatibility and release gates

| Platform | Status |
| --- | --- |
| macOS ARM64 | Native candidate and signed installation verified |
| Linux ARM64 | Offline installer fixture verified. H13 native build evidence remains separate |
| Linux x86_64 | CI configured, local native execution unverified |
| macOS x86_64 | Cross-build configured, native execution unverified |
| Windows | CI tests configured, no release installer or binary |

Before release, choose a license, verify all hosted artifacts and their attestations, provision an offline production signing key, distribute the pinned installer through a trusted channel, and verify native target installation.
Homebrew stable tap and Python publishing remain unconfigured.
H13 native Windows, x86_64 and hardware power-loss checks remain open.

## Release notes and migration

Version 0.1.0 is a local release candidate.
No migration is required for existing source installations.
Keep existing configuration and session directories when replacing the binary.
Use the installer rollback for its retained previous binary.
Review `verification.test_command` before relying on verified edits.
