#!/usr/bin/env python3
"""V11-UPD-02: writes update.json for a packaged release (to be signed by the owner).

python3 tools/make_update_manifest.py PACKAGE_DIR [--tag TAG] [--notes TEXT]

PACKAGE_DIR is the output of tools/package.py (it reads package.json there). The
manifest names the Windows zip at
https://github.com/gitouko/PlumSpirit/releases/download/<TAG>/<zip>, so TAG must be
the tag of the GitHub release the files are uploaded to (default: v<version>).

Then, on the owner's PC only (the secret key never leaves it):

    minisign -Sm update.json -s plumspirit-update.key -t "PlumSpirit <version> update"

and upload the zip, update.json and update.json.minisig to that release. PlumSpirit
checks the signature against the public key built into it (app/updater.rs) before it
downloads anything.
"""
import argparse
import hashlib
import json
import os
import re
import sys

PREFIX = "https://github.com/gitouko/PlumSpirit/releases/download/"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("package_dir")
    ap.add_argument("--tag")
    ap.add_argument("--notes", default="")
    a = ap.parse_args()
    pkg = json.load(open(os.path.join(a.package_dir, "package.json"), encoding="utf-8"))
    version = pkg["version"]
    tag = a.tag or f"v{version}"
    if not re.fullmatch(r"[A-Za-z0-9._-]{1,64}", tag):
        sys.exit(f"bad tag {tag!r}")
    zips = [n for n in pkg["archives"] if n.endswith("-win64.zip")]
    if len(zips) != 1:
        sys.exit("package.json must name exactly one Windows zip")
    name = zips[0]
    path = os.path.join(a.package_dir, name)
    data = open(path, "rb").read()
    sha = hashlib.sha256(data).hexdigest()
    if sha != pkg["archives"][name]:
        sys.exit("the zip does not match package.json")
    folder = pkg["folder"]
    manifest = {
        "schema": 1,
        "product": "PlumSpirit",
        "version": version,
        "package": {
            "name": name,
            "url": f"{PREFIX}{tag}/{name}",
            "bytes": len(data),
            "sha256": sha,
            "exe": f"{folder}/PlumSpirit.exe",
        },
        "notes": a.notes,
    }
    out = os.path.join(a.package_dir, "update.json")
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        json.dump(manifest, f, indent=1)
        f.write("\n")
    print(out)
    print(f'sign on your PC: minisign -Sm update.json -s plumspirit-update.key -t "PlumSpirit {version} update"')


if __name__ == "__main__":
    main()
