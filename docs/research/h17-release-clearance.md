# H17 release clearance

## Decision

**No-go for public release.** Local binary-beta preparation passed.
Owner license selection, signing custody, hosted provenance and final approval remain open.
No production key, tag, upload or publication was used.

## Proposed scope

| Component | Status |
|---|---|
| Version | `v0.1.0-beta.1` matches Cargo and the prepared installer. |
| macOS ARM64 | Native local release build, signed installation and scripted first task passed with disposable keys. |
| Linux ARM64 | Native Debian container release build and signed install, upgrade, rollback and uninstall passed with disposable keys. |
| Linux runtime | glibc and system `libdbus-1.so.3` required. CI builds on Ubuntu 24.04 ARM; older systems need separate compatibility checks. |
| Windows, x86_64 | No beta artifacts. Native release validation remains pending. |
| Homebrew, PyPI | Deferred. Wheel and source distribution builds are excluded from the release workflow. |

The workflow requires native ARM runners and matching version tags.
The local Linux build used isolated Debian headers and shared libraries with networking disabled.
Hosted builds, real attestations, clean downloaded installations and macOS quarantine/notarization behavior remain unverified.

## Licensing

The [locked inventory](../../packaging/locked-licenses.tsv) includes build, development and transitive packages.
The [target inventory](../../packaging/third-party-licenses.tsv) is broader than the linked beta binaries.
The [notices](../../devcode-THIRD-PARTY-NOTICES.txt) include the reviewed upstream license for `wincode` 0.6.3.
Its [locked upstream revision](https://github.com/anza-xyz/wincode/tree/06f83afe23d188780bc7212ed81270358019f125) contains a root LICENSE and no separate NOTICE file.

Syntect embeds compiled syntax and theme dumps.
Notices include the pinned Sublime Packages license, Rust and YAML syntax notices, InspiredGitHub and Solarized licenses, and Base16 TextMate license.
See [Syntect defaults](https://github.com/trishume/syntect/blob/8e5b9a72db01a99037efde3e8852e217947d929d/src/dumps.rs) and [Sublime Packages](https://github.com/sublimehq/Packages/tree/6945744b4f5f96d3fd27db079268b5757053072a).
Owner review should confirm the provenance of all embedded grammar and theme data before distribution.

Certificate data uses [CDLA-Permissive-2.0](https://github.com/rustls/webpki-roots).
Unicode and ICU data notices are included through their locked crate licenses.
The Linux binary links system D-Bus dynamically and does not bundle the system libraries in its archive.
Python wheels previously bundled native libraries with separate redistribution obligations and remain deferred.
Project license selection and any final legal clearance belong to the owner.

## Security and verification

The verifier rejects unexpected files, archive members, extended attributes, mismatched checksums, versions and failed provenance checks.
The archive contains only the executable and notices.
The signing preparation requires an independently approved fingerprint and rejects marked disposable candidates and keys.
Unmarked disposable keys cannot be distinguished cryptographically from owner keys.
The owner must establish offline custody and independently pin the production fingerprint.

Native disposable-key tests covered invalid signatures, corrupted archives, version mismatch, missing dependencies, interrupted installation, rollback and uninstall.
The provenance failure tests used a stubbed `gh`; hosted attestations remain unverified.
Formatting, Clippy, 750 Rust tests, 14 offline Python tests, release-verifier tests and `git diff --check` passed. Six Rust tests were ignored.
The [five commit groups](h15-change-groups.txt) account for 151 nonignored changed files.
The original 146 include five H16 paths missing from H15; H17 adds the Cargo manifest, lockfile, two license files and this report.
No staging occurred.

## Owner decisions and blockers

- Select the project license and approve third-party notices and embedded-data provenance.
- Approve GitHub Releases, the ARM-only beta scope and version.
- Establish offline signing-key custody and publish the fingerprint through an independently trusted channel.
- Review all five change groups and authorize a release commit and tag separately.
- Verify hosted attestations and actual downloaded installation before publication.
- Decide macOS signing and notarization requirements for the intended audience.
- Authorize H11 model and spending separately. Autonomous engineering quality remains unmeasured.

## Release procedure

Follow [packaging instructions](../../packaging/README.md#release-preparation) after owner approval.
The workflow creates an unpublished prerelease draft from the reviewed tag.
Verify the exact two archives against the reviewed commit, transfer them to offline custody, prepare the pinned installer and sign the manifest.
Verify the uploaded signature and checksums before the owner authorizes publication.
Distribute the installer and fingerprint through an independently trusted channel.

After owner authorization, use the commands in [packaging](../../packaging/README.md#release-preparation) to prepare and sign.
On the connected verification machine, the download and verification commands are

```sh
TAG=v0.1.0-beta.1
REPO=OWNER/REPO
COMMIT=REVIEWED_40_CHARACTER_SHA
mkdir "$DIST"
gh release download "$TAG" --repo "$REPO" --dir "$DIST" \
  --pattern 'devcode-*.tar.gz' --pattern 'devcode-*.tar.gz.sha256'
python3 -B packaging/verify-release.py "$DIST" "$TAG" "$REPO" "$COMMIT"
```

Set `DIST` to a new local directory before running these commands.
After offline signing and independent verification, an authorized owner may upload only `SHA256SUMS` and `SHA256SUMS.minisig` to the matching draft.
Publishing requires a separate owner decision.

## Rollback procedure

Run `sh install.sh --rollback` to restore the previous local binary and notices.
If no previous installation exists, install a previously verified, pinned release.
Use `sh install.sh --uninstall` to remove binaries while preserving user data.
For key compromise, withdraw affected releases and distribute a newly pinned installer through the trusted channel.
