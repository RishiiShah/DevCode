# Packaging

The sixth beta installs with `install.sh` or from source on macOS ARM64 and glibc Linux ARM64. Later tags also build x86_64 Linux and x86_64 Windows. The binary workflow excludes `v0.1.0-beta.1` and `v0.1.0-beta.2`.
Homebrew, PyPI wheels and source distributions are deferred.
Windows is not Tier 1 yet (PRD Gate 7). macOS x86_64 has no binary.
Project license: [Apache-2.0](../LICENSE).

## Release preparation

The checked-in `install.sh` pins one release: its version and the SHA-256 of each archive. It stays on the last published release until step 4.
The tag workflow builds four native archives, attests them, runs the installer with them on each platform, verifies their contents and stages an unpublished prerelease draft. The draft includes an `install.sh` with the new checksums.
A matching Cargo version is required.
No workflow publishes a release.
To build and test the binaries without a release, run `gh workflow run release.yml --ref BRANCH`.

1. After owner approval, create the release tag from the reviewed commit and allow the workflow to stage its draft.
2. Download the four archives and their `.sha256` files into a fresh directory. From the tagged checkout, run `python3 -B packaging/verify-release.py DIST v0.1.0-beta.6 OWNER/REPO COMMIT_SHA`. Confirm the commit independently.
3. In that directory, run `sh /path/to/DevCode/packaging/prepare-release.sh v0.1.0-beta.6`. Check that its `install.sh` equals the one in the draft.
4. Publish the draft, then commit that `install.sh` to `main`. Publish first, because the installer on `main` downloads from the published release.

## Installation and recovery

Run `curl -fsSL https://raw.githubusercontent.com/RishiiShah/DevCode/main/install.sh | sh`.
It installs the one version that it pins. For another version, use the `install.sh` attached to that release.
On Windows, run it in Git Bash. It installs `devcode.exe`.
Linux requires glibc 2.39 or newer and `libdbus-1.so.3`. Installation also requires `curl`, `tar` and `sha256sum` or `shasum`.
Shell profiles remain unchanged.

Run `sh install.sh --rollback` to restore `devcode.previous`.
Run `sh install.sh --uninstall` to remove installed binaries and notices.
Configuration, credentials and session data remain untouched.
After an uncatchable termination, inspect the installation directory and remove `.devcode-install-lock` only after confirming no installer is running.

## Trust

The pinned checksums protect against a changed or damaged download. They do not protect against a takeover of the GitHub account, which controls both `install.sh` and the releases.
If a release is compromised, delete its archives and commit an `install.sh` that pins a good release.

## Local checks

Run `sh packaging/test-installer.sh` for installer lifecycle and failure tests.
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
