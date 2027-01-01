# Packaging

The fourth beta installs from source on macOS ARM64 and glibc Linux ARM64. The binary workflow excludes `v0.1.0-beta.1` and `v0.1.0-beta.2`; the `v0.1.0-beta.3` and later tags stage an unpublished binary draft. The signing steps below are for future binary tags with matching versions.
Homebrew, PyPI wheels and source distributions are deferred.
Windows and x86_64 releases await native verification.
Project license: [Apache-2.0](../LICENSE).

## Release preparation

The checked-in `install.sh` refuses installation until prepared.
The tag workflow builds two native archives, attests them, verifies their contents and stages an unpublished prerelease draft.
A matching Cargo version is required.
No workflow publishes a release.

1. After owner approval, create the release tag from the reviewed commit and allow the workflow to stage its draft.
2. On a connected verification machine, download only the two archives and their checksum files into a fresh directory.
3. From the reviewed checkout, run `python3 -B packaging/verify-release.py DIST v0.1.0-beta.4 OWNER/REPO COMMIT_SHA`. Confirm the commit independently.
4. Transfer only the verified archives to a fresh offline signing directory. Keep private keys outside the directory.
5. Set `DEVCODE_RELEASE_KEY_SHA256` to the independently approved SHA-256 of the public key's second line without a newline. Run `sh /path/to/DevCode/packaging/prepare-release.sh /path/to/minisign.pub v0.1.0-beta.4` there.
6. Sign `SHA256SUMS` with `minisign -S -s /offline/path/to/minisign.key -m SHA256SUMS`. Verify with `minisign -V -p /path/to/minisign.pub -m SHA256SUMS`.
7. After independent review, attach `SHA256SUMS` and `SHA256SUMS.minisig` to the matching draft. Verify the uploaded assets and provenance before owner-authorized publication.
8. Distribute the generated installer through an independently trusted channel. Verify its hash and public-key fingerprint out of band. Never bootstrap trust from an unverified installer download.

Minisign 2 users must generate Ed25519 keys with `-G -E`.
The preparation script rejects marked disposable keys and mismatched fingerprints.
An unmarked key cannot be identified as disposable from its bytes. The independently approved fingerprint is the trust boundary.
Never reuse `dist/h14-rc/` or any disposable candidate for publication.

## Installation and recovery

Use `sh install.sh` with the trusted generated installer.
It defaults to its pinned beta version. Use `--version v0.1.0-beta.4` to select it explicitly.
Linux requires glibc and `libdbus-1.so.3`. Installation also requires `minisign`, `curl`, `tar` and `sha256sum` or `shasum`.
Shell profiles remain unchanged.

Run `sh install.sh --rollback` to restore `devcode.previous`.
Run `sh install.sh --uninstall` to remove installed binaries and notices.
Configuration, credentials and session data remain untouched.
After an uncatchable termination, inspect the installation directory and remove `.devcode-install-lock` only after confirming no installer is running.

## Key rotation and recovery

Generate a replacement Ed25519 key offline and independently approve its fingerprint.
Prepare and distribute a new installer through the trusted channel.
If a key is compromised, stop signing, withdraw affected releases and announce the compromised fingerprint through that channel.
Existing installers retain the old key and must be replaced.

## Local checks

Run `sh packaging/test-installer.sh` for disposable-key lifecycle and failure tests.
Run `python3 -B packaging/test-verify-release.py` for simulated provenance and artifact rejection tests.
For a native disposable candidate, run `cargo build --release --locked`, then `mkdir -p dist` and `sh packaging/local-candidate.sh target/release/devcode dist/h14-rc` with a new output directory.
Run `sh packaging/test-release-candidate.sh dist/h14-rc` and `python3 -B packaging/test-release-first-run.py PATH_TO_DEVCODE` against the extracted binary. The latter uses a loopback scripted provider.

Run `sh packaging/license-inventory.sh` for cached target dependency metadata.
Regenerate notices with `python3 -B packaging/third-party-notices.py packaging/third-party-licenses.tsv`.
For the full lock inventory, pipe `cargo metadata --locked --offline --format-version 1` into `python3 -B packaging/locked-licenses.py`.
See [H17 clearance](../docs/research/h17-release-clearance.md) for data, system-library and wheel limitations.

On Linux, `sh packaging/test-linux-keyring.sh target/release/devcode` uses a private D-Bus session and temporary home.
Debian and Ubuntu packages include `dbus-daemon`, `gnome-keyring` and `libsecret-tools`.
For container tests, use `docker run --init` to reap child processes.
