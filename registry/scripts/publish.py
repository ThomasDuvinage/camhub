#!/usr/bin/env python3
"""List an image this repository has just built, or update its entry.

  publish.py <camera dir> --repository owner/name --commit <sha> --image <ref@digest>

The entry is left alone when the camera's folder has not changed since the
listed commit, so an unrelated push does not release a new image to users.
"""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

import yaml

import registry
import submit
import validate_plugin as vp


def unchanged(since: str, commit: str, folder: str) -> bool:
    return subprocess.run(["git", "diff", "--quiet", since, commit, "--", folder]).returncode == 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("folder", help="camera directory, relative to the repository root")
    ap.add_argument("--repository", required=True)
    ap.add_argument("--commit", required=True)
    ap.add_argument("--image", required=True)
    args = ap.parse_args()

    manifest = vp.load_manifest(Path(args.folder) / "manifest.yaml")
    entry = submit.build_entry(manifest, args.repository, args.commit, args.image, f"{args.folder}/manifest.yaml")
    errors = submit.check(entry, manifest)
    if errors:
        for msg in errors:
            print(f"::error::{msg}")
        return 1

    # One file per name: an update replaces the entry, it never adds one.
    path = registry.REGISTRY / f"{entry['name']}.yaml"
    if path.is_file():
        old = yaml.safe_load(path.read_text())
        if unchanged(old["ref"], args.commit, args.folder):
            print(f"{entry['name']}: {args.folder} unchanged since {old['ref'][:12]}")
            return 0
    path.write_text(yaml.safe_dump(entry, sort_keys=False, allow_unicode=True))

    # The manifest is at hand, so it goes into the index without a download.
    previous = json.loads(registry.INDEX.read_text()) if registry.INDEX.is_file() else []
    others = [c for c in previous if c["name"] != entry["name"]]
    registry.INDEX.write_text(json.dumps([*others, {**entry, "manifest": manifest}], indent=2) + "\n")
    return registry.cmd_catalog(fetch=True)


if __name__ == "__main__":
    sys.exit(main())
