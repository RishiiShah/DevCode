# Packaging

The binary is `devcode`. The product name is not final, so every name below may change.

| Channel | Works today | What is needed to publish |
| :--- | :--- | :--- |
| `cargo install --git https://github.com/RishiiShah/DevCode` | yes | nothing |
| `install.sh` (release binaries) | after offline signing | use the signed release procedure below |
| Homebrew | `--HEAD` from a tap | create repo `homebrew-devcode`, copy `homebrew/devcode.rb` to `Formula/devcode.rb`; for stable installs add `url` and `sha256` |
| `pip` / `pipx` | build from source with maturin | upload wheels from the release to PyPI (needs a PyPI account or trusted publishing) |

Nothing here has been published. `release.yml` has not run yet.

## Signed POSIX release

The checked-in `install.sh` template refuses installation until prepared. The tag workflow builds archives and requests provenance attestations. Per-archive checksums alone cannot authorize installation.

1. On the offline signing machine, verify the provenance of all four intended tag archives before signing. Put only these trusted archives in a fresh directory outside the checkout.
2. From that directory, run `sh /path/to/DevCode/packaging/prepare-release.sh /path/to/minisign.pub`. This produces `SHA256SUMS` and an installer pinned to the supplied public key.
3. Run `minisign -S -s /offline/path/to/minisign.key -m SHA256SUMS`, then `minisign -V -p /path/to/minisign.pub -m SHA256SUMS`. Keep the private key offline.
4. Attach both `SHA256SUMS` and `SHA256SUMS.minisig` to the matching release. Distribute only the generated installer through the trusted channel in ARCH §6.3. Publish and independently verify the public-key fingerprint before launch.

Users need `minisign`, `curl`, `tar` and either `sha256sum` or `shasum`. Use `sh install.sh --version vX.Y.Z` with a prepared installer to pin a tag. Shell profiles are left unchanged.

Run `sh packaging/test-installer.sh` for a local fixture using disposable keys and file URLs.
