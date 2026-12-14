#!/usr/bin/env python3
"""Find newer releases of listed cameras and open one pull request for each.

  update.py [--dry-run]

Needs git, docker (buildx) and, without --dry-run, gh with GH_TOKEN.
A release is only proposed if its manifest is valid at that tag.
"""
from __future__ import annotations

import argparse
import re
import subprocess
import sys
import urllib.error

import yaml

import registry

TAG = re.compile(r"^v?(\d+)\.(\d+)\.(\d+)$")


def run(*cmd: str) -> str:
    return subprocess.run(cmd, check=True, capture_output=True, text=True, timeout=120).stdout.strip()


def version(tag: str) -> tuple[int, ...]:
    return tuple(int(n) for n in TAG.match(tag).groups())


def newest_tag(tags: list[str], current: str) -> str | None:
    """Highest release tag above `current`. Pre-releases are ignored."""
    newer = [t for t in tags if TAG.match(t) and version(t) > version(current)]
    return max(newer, key=version, default=None)


def remote_tags(repository: str) -> list[str]:
    out = run("git", "ls-remote", "--tags", "--refs", repository)
    return [line.split("refs/tags/", 1)[1] for line in out.splitlines()]


def digest(image: str) -> str:
    return run("docker", "buildx", "imagetools", "inspect", image, "--format", "{{.Manifest.Digest}}")


def repository_of(image: str) -> str:
    """Image reference without its tag and digest."""
    name = image.partition("@")[0]
    head, sep, last = name.rpartition("/")
    return head + sep + last.partition(":")[0]


def update(entry: dict) -> tuple[dict, dict] | None:
    """The entry for the newest release and its manifest, or None if up to date."""
    tag = newest_tag(remote_tags(entry["repository"]), entry["ref"])
    if tag is None:
        return None
    new = {**entry, "ref": tag}
    manifest = registry.fetch_manifest(new)
    errors = registry.check_manifest(new, manifest)
    if errors:
        raise ValueError(f"{tag}: {'; '.join(errors)}")
    image = manifest["docker_image"]
    # A new release must not quietly move to another image.
    if repository_of(image) != repository_of(entry["image"]):
        raise ValueError(f"{tag}: image moved to {repository_of(image)}; update the entry by hand")
    new["image"] = f"{repository_of(image)}@{digest(image)}"
    new["description"] = manifest["description"]
    return new, manifest


def open_pr(path, old: dict, new: dict, manifest: dict) -> None:
    name, tag = new["name"], new["ref"]
    branch = f"bump/{name}-{tag}"
    # Skip if already proposed, including a pull request that was closed.
    if run("gh", "pr", "list", "--state", "all", "--head", branch, "--json", "number") != "[]":
        print(f"{name}: {tag} already proposed")
        return
    try:
        before = registry.permissions(registry.fetch_manifest(old))
    except (OSError, urllib.error.URLError, ValueError, yaml.YAMLError):
        before = "n/a"
    body = (
        f"{new['repository']}/compare/{old['ref']}...{tag}\n\n"
        f"Permissions before: {before}\n\nPermissions after: {registry.permissions(manifest)}\n"
    )
    title = f"chore(registry): update {name} to {tag}"
    base = run("git", "rev-parse", "--abbrev-ref", "HEAD")
    run("git", "switch", "-c", branch)
    try:
        path.write_text(yaml.safe_dump(new, sort_keys=False, allow_unicode=True))
        run("git", "commit", "-m", title, "--", str(path))
        run("git", "push", "--force", "origin", branch)
        run("gh", "pr", "create", "--base", base, "--head", branch, "--title", title, "--body", body)
    finally:
        run("git", "switch", base)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--dry-run", action="store_true", help="only print what would change")
    args = ap.parse_args()

    failed = False
    for path, entry in registry.load_entries():
        try:
            found = update(entry)
            if found is None:
                print(f"{path.stem}: up to date")
                continue
            new, manifest = found
            print(f"{path.stem}: {entry['ref']} -> {new['ref']}")
            if not args.dry_run:
                open_pr(path, entry, new, manifest)
        except (OSError, KeyError, ValueError, yaml.YAMLError, urllib.error.URLError, subprocess.SubprocessError) as exc:
            # One broken camera must not stop the others.
            print(f"::warning file=registry/plugins/{path.name}::{getattr(exc, 'stderr', None) or exc}")
            failed = True
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
