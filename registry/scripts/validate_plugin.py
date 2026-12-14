#!/usr/bin/env python3
"""Validate a CamHub plugin manifest.

Usage: validate_plugin.py <manifest.yaml | camera-dir> [--strict]

Checks the manifest against schema/manifest.schema.json, then applies the
semantic rules a schema cannot express. Exit status is 1 on any error;
--strict also fails on warnings. Under GitHub Actions the findings are
emitted as workflow annotations.
"""
from __future__ import annotations

import argparse
import json
import os
import sys
from pathlib import Path

import yaml
from jsonschema import Draft202012Validator

SCHEMA_PATH = Path(__file__).resolve().parent.parent / "schema" / "manifest.schema.json"


def load_manifest(path: Path) -> dict:
    with path.open() as f:
        data = yaml.safe_load(f)
    if not isinstance(data, dict):
        raise ValueError("manifest must be a YAML mapping")
    return data


def _loc(err) -> str:
    return ".".join(str(p) for p in err.absolute_path) or "<root>"


def validate_data(data: dict, manifest_dir: Path | None = None) -> tuple[list[str], list[str]]:
    """Return (errors, warnings) for an already-parsed manifest."""
    schema = json.loads(SCHEMA_PATH.read_text())
    errors = [
        f"{_loc(e)}: {e.message}"
        for e in sorted(Draft202012Validator(schema).iter_errors(data), key=lambda e: list(e.absolute_path))
    ]
    warnings: list[str] = []

    image = data.get("docker_image")
    if isinstance(image, str) and "@sha256:" not in image:
        tag = image.rsplit("/", 1)[-1].partition(":")[2]
        if tag in ("", "latest"):
            warnings.append("docker_image: unpinned (no tag or ':latest'); pin a version tag")
    return errors, warnings


def validate_file(path: Path) -> tuple[list[str], list[str]]:
    try:
        data = load_manifest(path)
    except (OSError, yaml.YAMLError, ValueError) as exc:
        return [f"cannot read manifest: {exc}"], []
    return validate_data(data, path.parent)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("path", type=Path)
    ap.add_argument("--strict", action="store_true", help="treat warnings as errors")
    args = ap.parse_args()

    path = args.path / "manifest.yaml" if args.path.is_dir() else args.path
    errors, warnings = validate_file(path)

    gha = os.environ.get("GITHUB_ACTIONS") == "true"
    for level, items in (("error", errors), ("warning", warnings)):
        for msg in items:
            print(f"::{level} file={path}::{msg}" if gha else f"{level}: {path}: {msg}")

    if errors or (args.strict and warnings):
        return 1
    print(f"ok: {path}" + (f" ({len(warnings)} warning(s))" if warnings else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
