# H13 platform and durability evidence

## Compatibility matrix

| Platform | Evidence | Status |
| --- | --- | --- |
| macOS ARM64 | 741 Rust tests, 14 Python tests, bounded HFS+ ENOSPC, interrupted publication, sandbox enforcement, clean release install | Verified locally |
| Linux ARM64 | 740 Rust tests, 64 MiB tmpfs ENOSPC, clean release build and install smoke | Verified in offline container |
| Linux x86_64 | CI release build and clean artifact smoke | CI configured, local execution unverified |
| macOS x86_64 | CI cross-build and artifact architecture inspection | CI configured, native execution unverified |
| Windows | Native CI tests for NTFS locking, replacement, long paths, junctions, PowerShell, process cleanup and disposable Credential Manager entry | Native execution unavailable locally; CI results pending |

Linux container tests used a locally built static DBus library and disabled networking.
Both full Rust suites passed without failures. Linux ran as container root, so permission tests that require an unprivileged user can skip their injection.
Linux keyring service and bubblewrap enforcement still require a suitable native CI runner.
Windows releases are unsupported by the release workflow.
Windows UNC execution requires a separately supplied writable share for the ignored `native_unc_workspace` test.
Windows terminal and clipboard behavior require native interactive verification.

## Durability

- Blob data is synchronized before atomic hard-link publication. Batch completion synchronizes the blob directory.
- On macOS, individual files use `fsync`; the directory’s full sync flushes the device once per batch. Hardware power-loss behavior remains untested.
- Native macOS ARM64, 1,200 files, debug build. H12 measured 161 ms cold and 7 ms incremental. H13 measured 161 ms cold and 7 ms incremental.
- Using Rust’s per-file full sync took 4.47 s cold on this host. Batched device flushing avoids that regression.
- `sh packaging/test-durability.sh` runs ENOSPC recovery on a dedicated 64 MiB volume. The test refuses a host filesystem or a volume above 128 MiB.
- The interruption test kills a subprocess after observing the temporary blob. Any published blob must have a valid digest.
- Workspace writes revalidate paths at mutation time. Unix uses directory-relative no-follow opens and rejects hard-linked files.
- A failed write reports the retained pre-edit manifest. An interrupted in-place workspace write may still require manual recovery from its pre-state blob.

## Residual risks

- Windows directory synchronization and race-resistant parent traversal remain unverified. The Windows sandbox wrapper is unavailable.
- Unix directory handles cannot prevent an adversary moving an already-open directory outside the workspace. Concurrent edits can still race the final write.
- Filesystems without hard-link support fail closed for blob publication.
- Actual power cuts, native Windows Credential Manager and NTFS behavior, UNC shares, and signed release installation remain unverified locally.
- CI release smoke installs extracted binaries into clean temporary directories. Signed installer verification uses the existing disposable-key CI test.
