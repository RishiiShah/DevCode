#!/usr/bin/env python3
import hashlib
import io
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "packaging/verify-release.py"
TAG = "v0.1.0-beta.6"


class ReleaseVerification(unittest.TestCase):
    def test_binary_beta_checks_fail_closed(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            dist = root / "dist"
            dist.mkdir()
            notices = (ROOT / "devcode-THIRD-PARTY-NOTICES.txt").read_bytes()
            archives = []
            for target in ("aarch64-apple-darwin", "aarch64-unknown-linux-gnu",
                           "x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"):
                path = dist / f"devcode-{target}.tar.gz"
                archives.append(path)
                binary = "devcode.exe" if "windows" in target else "devcode"
                with tarfile.open(path, "w:gz") as archive:
                    for name, data, mode in ((binary, b"binary", 0o755),
                            ("devcode-THIRD-PARTY-NOTICES.txt", notices, 0o644)):
                        item = tarfile.TarInfo(name)
                        item.size, item.mode = len(data), mode
                        archive.addfile(item, io.BytesIO(data))

            def checksums():
                for path in archives:
                    digest = hashlib.sha256(path.read_bytes()).hexdigest()
                    path.with_name(path.name + ".sha256").write_text(f"{digest}  {path.name}\n")

            checksums()
            gh = root / "gh"
            gh.write_text('#!/bin/sh\nprintf "%s\\n" "$*" >> "$TRACE"\ntest "${FAIL_GH:-0}" = 0\n')
            gh.chmod(0o755)
            trace = root / "trace"
            env = {**os.environ, "PATH": f"{root}:{os.environ['PATH']}", "TRACE": str(trace)}

            def run(tag=TAG, extra=None):
                return subprocess.run([sys.executable, "-B", str(SCRIPT), str(dist), tag,
                                       "owner/repo", "a" * 40], env={**env, **(extra or {})},
                                      capture_output=True).returncode

            self.assertEqual(run(), 0)
            calls = trace.read_text().splitlines()
            self.assertEqual(len(calls), 4)
            self.assertTrue(all("--source-digest " + "a" * 40 in call for call in calls))
            self.assertNotEqual(run("v0.1.0"), 0)
            self.assertNotEqual(run(extra={"FAIL_GH": "1"}), 0)
            trace.unlink()
            extra = dist / "private.key"
            extra.write_bytes(b"private")
            self.assertNotEqual(run(), 0)
            self.assertFalse(trace.exists())
            extra.unlink()
            original = archives[0].read_bytes()
            with tarfile.open(archives[0], "w:gz") as archive:
                for name, data in (("devcode", b"binary"), ("private.key", b"private")):
                    item = tarfile.TarInfo(name)
                    item.size, item.mode = len(data), 0o755
                    archive.addfile(item, io.BytesIO(data))
            checksums()
            self.assertNotEqual(run(), 0)
            self.assertFalse(trace.exists())
            archives[0].write_bytes(original)
            archives[0].write_bytes(b"corrupt")
            self.assertNotEqual(run(), 0)
            checksums()
            self.assertNotEqual(run(), 0)
            self.assertFalse(trace.exists())


if __name__ == "__main__":
    unittest.main()
