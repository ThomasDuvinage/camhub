# Camera registry

The camera containers available for CamHub are listed in [PLUGINS.md](PLUGINS.md). Each one lives in its author's repository.

## Use a camera

From the repository root:

```bash
cargo run -p camhub-cli -- list --available   # cameras in the registry
cargo run -p camhub-cli -- add <name>         # show what it gets, then add it to config/cameras.yaml
cargo run -p camhub-cli -- list               # cameras in your config
cargo run -p camhub-cli -- remove <name>
```

Restart the supervisor afterwards. `-c <file>` edits another config.

With Docker only:

```bash
docker compose -f docker/supervisor/docker-compose.yml run --rm -v "$PWD/config:/edit" --entrypoint camhub supervisor -c /edit/cameras.yaml add <name>
```

## List your camera

No token or secret is needed.

1. Copy [template/](template) into your repository, including `.github/`.
2. Add a `Dockerfile` and fill in `manifest.yaml`.
3. Push a release tag that matches the manifest's `version`, e.g. `v0.1.0`.
4. Make the image public, in your package's settings on GitHub.
5. Open the release run's summary, click **Open the pull request** and confirm.

For later releases, change `version` and `docker_image` in the manifest and push the tag. The update pull request is opened for you within a day.

## Built-in cameras

[CI](../.github/workflows/ci.yml) lists the webcam image itself: after a push to `main` that changes `docker/webcam_docker`, it pins the new image in the registry. Such entries point to a commit instead of a release tag.

A camera can only be listed once: entries can't share a repository and manifest, or an image. `camhub add` also refuses a camera when your config already has a rule for the same devices.

## Review

Camera containers run on users' machines, often as root and sometimes privileged, so every listing and update is merged by hand. Entries pin the image by digest. Before merging, check the requested permissions against the Dockerfile.

## Maintaining

```bash
pip install pyyaml jsonschema
python -m unittest discover -s registry/tests
python registry/scripts/registry.py validate --fetch
python registry/scripts/update.py --dry-run          # needs docker buildx
```

The GitHub repository needs:

- to be public, so camera repositories can use the [actions](../actions);
- a `v1` tag on the latest compatible commit, which camera workflows refer to;
- "Allow GitHub Actions to create and approve pull requests" turned on, for [update.yml](../.github/workflows/update.yml);
- branch protection that lets [registry.yml](../.github/workflows/registry.yml) push `PLUGINS.md`.

Pull requests opened by the update workflow don't start other workflows. It validates the manifest before opening them.
