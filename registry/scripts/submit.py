#!/usr/bin/env python3
"""Print a one-click link that lists a released camera in the registry.

Runs in the camera repository's CI. It needs no token: the link opens GitHub's
"new file" page, which forks the registry and opens the pull request.
"""
from __future__ import annotations

import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

import yaml
from jsonschema import Draft202012Validator

import registry
import validate_plugin as vp


def build_entry(manifest: dict, repository: str, ref: str, image: str, manifest_path: str) -> dict:
    entry = {
        "name": manifest.get("name"),
        "description": manifest.get("description"),
        "author": manifest.get("author"),
        "repository": f"https://github.com/{repository}",
        "ref": ref,
        "image": image,
    }
    if manifest.get("license"):
        entry["license"] = manifest["license"]
    if manifest_path != "manifest.yaml":
        entry["manifest_path"] = manifest_path
    return entry


def check(entry: dict, manifest: dict) -> list[str]:
    schema = json.loads(registry.ENTRY_SCHEMA.read_text())
    errors = [f"{'.'.join(map(str, e.absolute_path))}: {e.message}" for e in Draft202012Validator(schema).iter_errors(entry)]
    return errors or registry.check_manifest(entry, manifest)


def new_file_url(registry_repo: str, branch: str, name: str, text: str) -> str:
    query = urllib.parse.urlencode({"filename": f"registry/plugins/{name}.yaml", "value": text})
    return f"https://github.com/{registry_repo}/new/{branch}?{query}"


def is_listed(registry_repo: str, branch: str, name: str) -> bool:
    url = f"https://raw.githubusercontent.com/{registry_repo}/{branch}/registry/plugins/{name}.yaml"
    try:
        with urllib.request.urlopen(url, timeout=20):  # noqa: S310 - fixed https host
            return True
    except urllib.error.URLError:
        return False


def main() -> int:
    env = os.environ
    path = Path(env.get("CAMERA_PATH", ".")) / "manifest.yaml"
    try:
        manifest = vp.load_manifest(path)
        # Path inside the repository, as the registry will fetch it.
        manifest_path = path.resolve().relative_to(Path(env["GITHUB_WORKSPACE"]).resolve()).as_posix()
        entry = build_entry(manifest, env["GITHUB_REPOSITORY"], env["GITHUB_REF_NAME"], env["IMAGE"], manifest_path)
        errors = check(entry, manifest)
    except (OSError, ValueError, yaml.YAMLError) as exc:
        errors = [str(exc)]
    if errors:
        for msg in errors:
            print(f"::error::{msg}")
        return 1

    repo, branch, name = env["REGISTRY"], env.get("REGISTRY_BRANCH", "master"), entry["name"]
    if is_listed(repo, branch, name):
        summary = f"`{name}` is already listed. The registry opens the update pull request itself.\n"
    else:
        text = yaml.safe_dump(entry, sort_keys=False, allow_unicode=True)
        url = new_file_url(repo, branch, name, text)
        summary = (
            f"### List `{name}` in the camera registry\n\n"
            f"[**Open the pull request**]({url}), then confirm on GitHub.\n\n"
            f"```yaml\n{text}```\n"
        )
    print(summary)
    if env.get("GITHUB_STEP_SUMMARY"):
        with open(env["GITHUB_STEP_SUMMARY"], "a") as f:
            f.write(summary)
    return 0


if __name__ == "__main__":
    sys.exit(main())
