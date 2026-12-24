# H15 release consolidation

## Decision

Local consolidation complete. Public release remains blocked.
No commits, pushes, publication, production signing or live model calls occurred.
Owner decisions remain project license, channels, signing-key custody, initial scope and H11 model budget.

## Repository

Proposed commit groups accounted for tracked changes and untracked deliverables. The list was removed after the commits landed.
Groups are suggestions. Runtime changes can share dependencies across groups and may need combined commits.
Review the diff and run verification before any authorized commit.
No files were staged.

- Preserve the existing `.claude/worktrees/` directory. It is a separate working tree and now ignored.
- Ignore generated Python caches and private signing files. Existing caches remain untouched.
- Preserve H14's ignored candidate for local evidence only. Never publish it.
- Retain `reference_adapter.py` for its active protocol tests.
- Retain the earlier DevCode/Pi results as historical evidence. The seven-harness leaderboard owns current comparisons.
- Retain the bounded durability scripts and benchmark fixtures for CI and repeatable checks.

## Licensing

[Locked inventory](../../packaging/locked-licenses.tsv) covers 314 third-party packages, including 21 direct dependencies.
[Target inventory](../../packaging/third-party-licenses.tsv) covers 208 package entries across five targets, including build and development dependencies.
[Locked inventory](../../packaging/locked-licenses.tsv) also includes packages outside those targets.
[Third-party notices](../../devcode-THIRD-PARTY-NOTICES.txt) collect cached license texts and map packages to text hashes.
The inventory includes optional platform dependencies and is broader than any one binary.
The project license remains an owner decision.

Direct dependencies declare MIT, Apache-2.0, or dual permissive terms.
Transitive data includes Unicode-3.0 and CDLA-Permissive-2.0.
`wincode` declares Apache-2.0 but its cached crate contains no standalone license file. Confirm upstream notices before redistribution.
Review embedded syntax/theme data from pinned Syntect and certificate/Unicode data separately.

MIT requires preservation of copyright and permission notices. Apache-2.0 §4 requires a license copy, applicable NOTICE contents and modification notices.
See [MIT](https://opensource.org/license/mit), [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) and [SPDX identifiers](https://spdx.org/licenses/).
The generated notice collection is a starting inventory. It does not establish complete legal clearance.

The locally built Linux wheel bundled libcap, D-Bus, libgcrypt, libgpg-error, LZ4, liblzma, systemd and Zstandard.
Debian copyright metadata identifies LGPL terms for libsystemd and libgpg-error, among other component-specific terms.
Review actual wheel contents, license texts, source availability and redistribution obligations for each release environment.
The release verifier rejects wheels with bundled native libraries pending owner review.

Peer package metadata in the disconnected image reports Codex and Gemini Apache-2.0, Pi and OpenCode MIT, and Aider's Apache classifier.
Claude Code refers to its own license terms. Do not redistribute the peer benchmark image.
H10 records mechanism-level adaptations. Text search found no explicit copied implementation or attribution markers in production source.
Peer source clones were unavailable for a line-by-line comparison. Review any copied code before release.

## Release trust

The production preparation script requires an independently approved key fingerprint.
Marked disposable keys and candidate directories are rejected.
An operator who deliberately approves a development fingerprint defeats that trust boundary. Keep the approved pin outside the checkout.
The release verifier checks artifact hashes, target coverage, package versions, notices, and GitHub attestations against the reviewed commit.
Its offline test substitutes a failing or successful `gh` executable. Real hosted attestations remain unverified.
The disconnected signing fixture uses disposable Ed25519 keys and checks wrong keys, signatures, corruption, rollback and uninstall.
See [signing and rotation](../../packaging/README.md).

Linux ARM64 release binary was built from the current tree in a network-disabled container.
Its disposable signed candidate installed and ran successfully, including a scripted failing test, scoped edit, passing test and verified completion.
Maturin 1.17.0 built a native Linux wheel and sdist offline with notices included.
The wheel's bundled native libraries prevent the release verifier from accepting it.
Hosted workflow execution, production signatures and clean installation on other release targets remain pending.

## Platform status

| Platform | Evidence |
| --- | --- |
| Linux ARM64 | Native release build, signed installation and scripted coding task passed in a disconnected container. |
| Linux x86_64 | Native execution unavailable. Existing CI covers x86_64 Linux. |
| macOS ARM64 | H14 signed installation passed. H15 changed installer notice handling, verified on Linux. |
| macOS x86_64 | Rosetta can execute x86 commands. Native Intel execution remains unavailable. |
| Windows | Native NTFS, credentials, terminal and installer remain unverified locally. Windows installer is unsupported. |
| All | Actual hardware power-loss behavior remains unverified. |

## Developer review

- Installation and provider setup use checkout installation, `devcode auth login NAME` and a direct prompt. Missing credentials report remediation.
- Context discovery, scope declaration, approval and session controls are covered by existing scripted tests.
- `--yes` approves file edits. Shell commands retain their policy and approval checks.
- Missing credentials identify `auth login` and the expected environment variable. Resume and rollback require retained state.
- A release binary completed a read-only request and a verified coding task against a loopback provider.
- A configured test command must run before a Class A edit and again after it. Explain this in onboarding.
- Prioritize clearer verification setup and failure messages before adding shortcuts that weaken approval.
- Resume and rollback depend on retained local state. Keep state directories during upgrades.
- The [seven-harness comparison](../../eval/h10/results/seven-harness/leaderboard.md) recorded 60/60 scripted correct trials per harness.
- Pi used four tools per task versus DevCode's five. Aider used a different edit protocol. DevCode enforced verification and rejected unrelated writes in the tested trajectories.
- Peer interactive permissions, live model quality, costs and real onboarding times remain unmeasured. H11 requires separate authorization.

Prioritize test-command discovery and clearer verification rejection guidance after release blockers.
The scripted task required an exact matching failing test command before editing.

## Verification

Rust formatting, Clippy and full native macOS ARM64 tests passed with 741 passed and 6 ignored.
The 14 offline evaluation tests and release-verifier failure tests passed.
Linux ARM64 signed lifecycle and scripted coding tests passed.
Wheel and sdist builds passed locally. Their hosted provenance and distribution clearance remain open.
