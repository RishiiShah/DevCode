#!/usr/bin/env python3
"""Inventory all locked package licenses from cargo metadata on stdin."""
import csv
import json
import sys


def main():
    data = json.load(sys.stdin)
    root = next(n for n in data["resolve"]["nodes"] if n["id"] == data["resolve"]["root"])
    direct = {
        dep["pkg"]: ",".join(sorted({kind["kind"] or "normal" for kind in dep["dep_kinds"]}))
        for dep in root["deps"]
    }
    writer = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    writer.writerow(("package", "version", "relationship", "license", "license_file"))
    for package in sorted(data["packages"], key=lambda p: (p["name"], p["version"], p["id"])):
        if package["id"] == root["id"]:
            continue
        writer.writerow((package["name"], package["version"], direct.get(package["id"], "transitive"),
                         package["license"] or "UNDECLARED",
                         "present" if package["license_file"] else ""))


if __name__ == "__main__":
    main()
