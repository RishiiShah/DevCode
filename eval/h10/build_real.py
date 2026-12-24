#!/usr/bin/env python3
"""Build the H10 bridge from locally cached images and Cargo dependencies."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import uuid

ROOT = Path(__file__).resolve().parents[2]


def file_hash(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def source_hashes(root):
    paths = [root / "Cargo.toml", root / "Cargo.lock", root / "eval/h10/build_real.py",
             root / "eval/h10/Dockerfile.real", root / "eval/h10/real_bridge.py",
             root / "eval/h10/peer_protocol.py", root / "docs/research/peer_wire.py",
             *sorted((root / "src").rglob("*.rs"))]
    if any(path.is_symlink() for path in paths):
        raise ValueError("provenance inputs must be regular files")
    return {path.relative_to(root).as_posix(): file_hash(path) for path in paths}


def run(*args):
    subprocess.run(list(args), check=True)


def local_image(name):
    subprocess.run(["docker", "image", "inspect", name], stdout=subprocess.DEVNULL, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", default="devcode-peer-bench:1")
    parser.add_argument("--rust", default="rust:1.100-bookworm")
    parser.add_argument("--tag", required=True)
    args = parser.parse_args()
    local_image(args.base)
    local_image(args.rust)
    cargo = Path.home() / ".cargo"
    for name in ("registry", "git"):
        if not (cargo / name).is_dir():
            parser.error(f"missing Cargo cache {cargo / name}")
    sources = source_hashes(ROOT)
    with tempfile.TemporaryDirectory(prefix="h10-build-", dir="/tmp") as tmp:
        tmp = Path(tmp)
        project = tmp / "project"
        project.mkdir()
        (project / "src").mkdir()
        manifest = (ROOT / "Cargo.toml").read_text()
        section = """[target.'cfg(target_os = "linux")'.dependencies]"""
        if section not in manifest:
            raise ValueError("Linux dependency section missing")
        manifest = manifest.replace(section, section + '\nlibdbus-sys = { version = "0.2.7", features = ["vendored"] }', 1)
        (project / "Cargo.toml").write_text(manifest)
        shutil.copyfile(ROOT / "Cargo.lock", project / "Cargo.lock")
        name = "h10-build-" + uuid.uuid4().hex
        mounts = [(ROOT / "src", "/project/src", True), (project, "/project", False),
                  (cargo / "registry", "/cache/registry", True), (cargo / "git", "/cache/git", True),
                  (tmp, "/out", False)]
        import os
        cmd = ["docker", "run", "--rm", "--pull", "never", "--network", "none", "--name", name,
               "--user", f"{os.getuid()}:{os.getgid()}", "--env", "HOME=/tmp"]
        for source, target, readonly in mounts:
            if "," in str(source):
                raise ValueError("mount path contains a comma")
            cmd += ["--mount", f"type=bind,source={source},target={target}" + (",readonly" if readonly else "")]
        cmd += ["--workdir", "/project", "--env", "CARGO_HOME=/tmp/cargo",
                "--env", "CARGO_TARGET_DIR=/out/target", "--env", "CARGO_PROFILE_DEV_DEBUG=0",
                "--env", "CARGO_INCREMENTAL=0", "--env", "CARGO_BUILD_JOBS=2",
                "--entrypoint", "sh", args.rust, "-c",
                "mkdir -p /tmp/cargo && ln -s /cache/registry /tmp/cargo/registry && "
                "ln -s /cache/git /tmp/cargo/git && cargo build --offline --bin devcode"]
        try:
            run(*cmd)
        finally:
            subprocess.run(["docker", "rm", "-f", name], stdout=subprocess.DEVNULL,
                           stderr=subprocess.DEVNULL, check=False)
        context = tmp / "context"
        context.mkdir()
        for source, target in [(tmp / "target/debug/devcode", "devcode"),
                               (ROOT / "docs/research/peer_wire.py", "peer_wire.py"),
                               (ROOT / "eval/h10/real_bridge.py", "real_bridge.py"),
                               (ROOT / "eval/h10/peer_protocol.py", "peer_protocol.py"),
                               (ROOT / "eval/h10/Dockerfile.real", "Dockerfile")]:
            shutil.copyfile(source, context / target)
        if source_hashes(ROOT) != sources:
            raise RuntimeError("source changed during build")
        provenance = dict(version=1, sources=sources, base_image=args.base, rust_image=args.rust,
                          build_manifest_sha256=file_hash(project / "Cargo.toml"),
                          build_lock_sha256=file_hash(project / "Cargo.lock"),
                          context={p.name: file_hash(p) for p in sorted(context.iterdir())})
        (context / "provenance.json").write_text(json.dumps(provenance, sort_keys=True, indent=2) + "\n")
        run("docker", "build", "--network", "none", "--pull=false",
            "--build-arg", "BASE_IMAGE=" + args.base, "-t", args.tag, str(context))


if __name__ == "__main__":
    main()
