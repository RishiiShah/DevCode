#!/usr/bin/env python3
"""Collect cached crate license texts for the supplied target inventory."""
import hashlib
import os
from pathlib import Path
import re
import sys


def main():
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    registry = home / "registry/src"
    rows = Path(sys.argv[1]).read_text().splitlines()[1:]
    packages = sorted({row.split("\t")[1] for row in rows})
    texts = {}
    index = []
    for package in packages:
        match = re.match(r"^(\S+) v(\S+)", package)
        if not match:
            raise ValueError(f"invalid package: {package}")
        name, version = match.groups()
        dirs = sorted(registry.glob(f"*/{name}-{version}"))
        if not dirs and name == "syntect":
            dirs = sorted((home / "git/checkouts").glob("syntect-*/*"))
        if not dirs:
            raise FileNotFoundError(package)
        ids = []
        for file in sorted(dirs[0].iterdir()):
            if not file.is_file() or not re.match(
                r"(?i)^(license|licence|copying|notice|copyright|unlicense)([._-]|$)", file.name
            ):
                continue
            data = file.read_bytes()
            digest = hashlib.sha256(data).hexdigest()
            texts[digest] = data.decode("utf-8")
            ids.append(f"{file.name}={digest}")
        if package == "wincode v0.6.3" and not ids:
            file = Path(__file__).parent / "licenses/wincode-LICENSE"
            data = file.read_bytes()
            digest = hashlib.sha256(data).hexdigest()
            if digest != "c71d239df91726fc519c6eb72d318ec65820627232b2f796219e87dcf35d0ab4":
                raise ValueError("wincode license differs from reviewed upstream")
            texts[digest] = data.decode("utf-8")
            ids.append(f"upstream LICENSE={digest}")
        index.append(f"{package}: {', '.join(ids) if ids else 'NO LICENSE FILE IN CRATE'}")
    print("DevCode third-party notices")
    print("Includes normal, build and development dependencies for supported targets.")
    print("Review target applicability, embedded assets and missing notices before redistribution.\n")
    print("\n".join(index))
    for digest, text in sorted(texts.items()):
        print(f"\n===== SHA256 {digest} =====\n{text}")
    if any(package.startswith("syntect v") for package in packages):
        print("\n===== Syntect embedded syntax and theme data =====")
        print((Path(__file__).parent / "licenses/syntect-assets.txt").read_text(), end="")


if __name__ == "__main__":
    main()
