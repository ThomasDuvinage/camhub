#!/usr/bin/env python3
"""Maintain the CamHub plugin registry.

  registry.py validate [--fetch]   check registry/plugins/*.yaml
  registry.py catalog  [--fetch]   write PLUGINS.md and index.json (what `camhub` reads)

--fetch downloads each camera's manifest from its repository at the
pinned ref, validates it and checks it against the registry entry. It needs
network access, so it is used in CI but optional locally.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path

import yaml
from jsonschema import Draft202012Validator

import validate_plugin as vp

ROOT = Path(__file__).resolve().parent.parent
REGISTRY = ROOT / "plugins"
ENTRY_SCHEMA = ROOT / "schema" / "registry-entry.schema.json"
CATALOG = ROOT / "PLUGINS.md"
INDEX = ROOT / "index.json"


def load_entries() -> list[tuple[Path, dict]]:
    return [(p, yaml.safe_load(p.read_text()) or {}) for p in sorted(REGISTRY.glob("*.yaml"))]


def fetch_manifest(entry: dict) -> dict:
    """Download a plugin manifest at its pinned ref.

    Private repositories need a token: set CAMHUB_FETCH_TOKEN (or GITHUB_TOKEN)
    to one that can read the plugin repository. The token is only ever sent to
    api.github.com.
    """
    owner_repo = entry["repository"].removeprefix("https://github.com/")
    path = entry.get("manifest_path", "manifest.yaml")
    token = os.environ.get("CAMHUB_FETCH_TOKEN") or os.environ.get("GITHUB_TOKEN")
    if token:
        url = f"https://api.github.com/repos/{owner_repo}/contents/{path}?ref={entry['ref']}"
        headers = {"Authorization": f"Bearer {token}", "Accept": "application/vnd.github.raw+json"}
    else:
        url = f"https://raw.githubusercontent.com/{owner_repo}/{entry['ref']}/{path}"
        headers = {}
    request = urllib.request.Request(url, headers=headers)
    try:
        with urllib.request.urlopen(request, timeout=20) as resp:  # noqa: S310 - fixed https hosts
            data = yaml.safe_load(resp.read())
    except urllib.error.HTTPError as exc:
        hint = "" if token else " (private repository? set CAMHUB_FETCH_TOKEN)"
        raise ValueError(f"HTTP {exc.code} fetching {owner_repo}@{entry['ref']}:{path}{hint}") from exc
    if not isinstance(data, dict):
        raise ValueError("manifest must be a YAML mapping")
    return data


def repository_of(image: str) -> str:
    """Image reference without its tag and digest."""
    name = image.partition("@")[0]
    head, sep, last = name.rpartition("/")
    return head + sep + last.partition(":")[0]


def check_entry(path: Path, entry: dict, fetch: bool) -> list[str]:
    schema = json.loads(ENTRY_SCHEMA.read_text())
    errors = [
        f"{'.'.join(map(str, e.absolute_path)) or '<root>'}: {e.message}"
        for e in Draft202012Validator(schema).iter_errors(entry)
    ]
    if errors:
        return errors
    if entry["name"] != path.stem:
        errors.append(f"name '{entry['name']}' must match the file name '{path.stem}.yaml'")

    if not fetch:
        return errors
    try:
        manifest = fetch_manifest(entry)
    except (OSError, urllib.error.URLError, ValueError, yaml.YAMLError) as exc:
        return errors + [f"cannot load manifest: {exc}"]

    return errors + check_manifest(entry, manifest)


def check_manifest(entry: dict, manifest: dict) -> list[str]:
    """The manifest at the pinned ref must be valid and agree with the entry."""
    m_errors, _ = vp.validate_data(manifest)
    errors = [f"manifest: {e}" for e in m_errors]
    if manifest.get("name") != entry["name"]:
        errors.append(f"manifest name '{manifest.get('name')}' differs from registry name '{entry['name']}'")
    is_commit = re.fullmatch(r"[0-9a-f]{40}", entry["ref"])
    if not is_commit and str(manifest.get("version")) != entry["ref"].removeprefix("v"):
        errors.append(f"manifest version '{manifest.get('version')}' differs from tag '{entry['ref']}'")
    image = manifest.get("docker_image")
    if isinstance(image, str) and repository_of(image) != repository_of(entry["image"]):
        errors.append(f"manifest image '{repository_of(image)}' differs from registry image '{repository_of(entry['image'])}'")
    return errors


def duplicates(entries: list[tuple[Path, dict]]) -> list[tuple[Path, str]]:
    """The same camera listed under two names. (Names are unique: one file each.)"""
    seen: dict[tuple, str] = {}
    errors = []
    for path, entry in entries:
        keys = []
        if "repository" in entry:
            keys.append(("source", entry["repository"].lower(), entry.get("manifest_path", "manifest.yaml")))
        if "image" in entry:
            keys.append(("image", repository_of(entry["image"]).lower()))
        for key in keys:
            if key in seen:
                errors.append((path, f"same {key[0]} as '{seen[key]}'"))
                break
        for key in keys:
            seen.setdefault(key, path.stem)
    return errors


def cmd_validate(fetch: bool) -> int:
    entries = load_entries()
    gha = os.environ.get("GITHUB_ACTIONS") == "true"
    errors = [(path, msg) for path, entry in entries for msg in check_entry(path, entry, fetch)]
    errors += duplicates(entries)
    failed = len(errors)
    for path, msg in errors:
        rel = path.relative_to(ROOT.parent)
        print(f"::error file={rel}::{msg}" if gha else f"error: {rel}: {msg}")
    if failed:
        return 1
    print(f"ok: {len(entries)} registry entr{'y' if len(entries) == 1 else 'ies'}")
    return 0


def permissions(manifest: dict | None) -> str:
    """What the container gets from the host, for reviewers and users."""
    if manifest is None:
        return "n/a"
    out = []
    if manifest.get("requires_privileged"):
        out.append("**privileged**")
    if manifest.get("requires_network"):
        out.append("host network")
    if manifest.get("requires_ipc_host"):
        out.append("host IPC")
    if manifest.get("requires_gpu"):
        out.append("GPU")
    out += [f"`{d}`" for d in manifest.get("requires_devices") or []]
    out += [f"volume `{v}`" for v in manifest.get("volumes") or []]
    return ", ".join(out) or "none declared"


def cell(text: str) -> str:
    return " ".join(text.split()).replace("|", "\\|")


def snapshot(entries: list[dict], previous: list[dict], fetch: bool) -> list[dict]:
    """Each entry with its manifest, as published in index.json.

    An unchanged entry keeps the manifest it was reviewed with, so moving a tag
    later does not change what users get.
    """
    reviewed = {c["name"]: c for c in previous}
    cameras = []
    for entry in entries:
        old = reviewed.get(entry["name"])
        if old and (old["ref"], old["image"]) == (entry["ref"], entry["image"]):
            manifest = old["manifest"]
        elif fetch:
            try:
                manifest = fetch_manifest(entry)
            except (OSError, urllib.error.URLError, ValueError, yaml.YAMLError) as exc:
                print(f"warning: {entry['name']}: not indexed: {exc}")
                continue
            if check_manifest(entry, manifest):
                print(f"warning: {entry['name']}: not indexed: its manifest is invalid")
                continue
        else:
            continue
        cameras.append({**entry, "manifest": manifest})
    return cameras


def cmd_catalog(fetch: bool) -> int:
    previous = json.loads(INDEX.read_text()) if INDEX.is_file() else []
    cameras = snapshot([entry for _, entry in load_entries()], previous, fetch)
    INDEX.write_text(json.dumps(cameras, indent=2) + "\n")
    rows = []
    for entry in cameras:
        manifest = entry["manifest"]
        source = f"[{entry['repository'].removeprefix('https://github.com/')}]({entry['repository']}/tree/{entry['ref']}) @ `{entry['ref'][:12]}`"
        rows.append(
            f"| `{entry['name']}` | {cell(entry['description'])} | {cell(', '.join(entry.get('hardware', [])) or '-')} "
            f"| {permissions(manifest)} | {source} |"
        )
    text = (
        "# Camera catalog\n\n"
        "<!-- Generated by scripts/registry.py catalog. Do not edit by hand. -->\n\n"
        "To list your camera, see the [README](README.md).\n\n"
        "| Camera | Description | Hardware | Permissions | Source |\n"
        "| --- | --- | --- | --- | --- |\n" + "\n".join(rows) + "\n"
    )
    CATALOG.write_text(text)
    print(f"wrote {CATALOG.relative_to(ROOT)} ({len(rows)} cameras)")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("command", choices=["validate", "catalog"])
    ap.add_argument("--fetch", action="store_true", help="download the manifests")
    args = ap.parse_args()
    return cmd_validate(args.fetch) if args.command == "validate" else cmd_catalog(args.fetch)


if __name__ == "__main__":
    sys.exit(main())
