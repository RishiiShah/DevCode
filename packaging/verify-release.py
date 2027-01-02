#!/usr/bin/env python3
"""Verify the binary-only beta before draft staging."""
import hashlib
from pathlib import Path
import re
import subprocess
import sys
import tarfile

TARGETS = ("aarch64-apple-darwin", "aarch64-unknown-linux-gnu",
           "x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc")
ROOT = Path(__file__).resolve().parent.parent


def release_version():
    match = re.search(r'^version = "([^"]+)"$', (ROOT / "Cargo.toml").read_text(), re.M)
    if not match:
        raise ValueError("missing Cargo package version")
    return match.group(1)


def verify(directory, tag, repo, commit):
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9.-]+)?", tag):
        raise ValueError("invalid release tag")
    if tag != f"v{release_version()}":
        raise ValueError("release tag differs from Cargo.toml")
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("expected immutable commit SHA")
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo):
        raise ValueError("invalid repository")
    archives = [directory / f"devcode-{target}.tar.gz" for target in TARGETS]
    expected = set(archives + [p.with_name(p.name + ".sha256") for p in archives])
    if set(directory.iterdir()) != expected or any(p.is_symlink() or not p.is_file() for p in expected):
        raise ValueError("unexpected or missing release artifacts")
    notices = (ROOT / "devcode-THIRD-PARTY-NOTICES.txt").read_bytes()
    for artifact in archives:
        digest = hashlib.sha256()
        with artifact.open("rb") as stream:
            for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(chunk)
        if artifact.with_name(artifact.name + ".sha256").read_text() != f"{digest.hexdigest()}  {artifact.name}\n":
            raise ValueError(f"checksum mismatch: {artifact.name}")
        binary = "devcode.exe" if "windows" in artifact.name else "devcode"
        with tarfile.open(artifact, "r:gz") as archive:
            members = archive.getmembers()
            if (len(members) != 2 or {m.name for m in members} != {binary, "devcode-THIRD-PARTY-NOTICES.txt"}
                    or not all(m.isfile() for m in members)
                    or any("xattr" in key.lower() for m in members for key in m.pax_headers)
                    or not archive.getmember(binary).mode & 0o111
                    or archive.getmember(binary).size > 256 * 1024 * 1024
                    or archive.getmember("devcode-THIRD-PARTY-NOTICES.txt").size != len(notices)):
                raise ValueError(f"invalid binary archive: {artifact.name}")
            if archive.extractfile("devcode-THIRD-PARTY-NOTICES.txt").read() != notices:
                raise ValueError(f"incorrect notices: {artifact.name}")
    for artifact in archives:
        subprocess.run(["gh", "attestation", "verify", str(artifact), "--repo", repo,
                        "--signer-workflow", f"{repo}/.github/workflows/release.yml",
                        "--source-ref", f"refs/tags/{tag}", "--source-digest", commit], check=True)


if __name__ == "__main__":
    if len(sys.argv) != 5:
        sys.exit("usage: verify-release.py DIST TAG OWNER/REPO COMMIT")
    try:
        verify(Path(sys.argv[1]), *sys.argv[2:])
    except (ValueError, OSError, tarfile.TarError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
