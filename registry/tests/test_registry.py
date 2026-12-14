import sys
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import registry  # noqa: E402
import validate_plugin as vp  # noqa: E402

SHA = "a" * 64
ENTRY = {
    "name": "my_cam",
    "description": "test",
    "author": "me",
    "repository": "https://github.com/me/my-cam",
    "ref": "v1.0.0",
    "image": f"ghcr.io/me/my-cam@sha256:{SHA}",
}
MANIFEST = {
    "name": "my_cam",
    "version": "1.0.0",
    "description": "test",
    "author": "me",
    "runtime_type": "docker",
    "docker_image": "ghcr.io/me/my-cam:1.0.0",
    "connection_type": "usb",
    "supported_ids": [["1234", "5678"]],
}


def check(entry=None, manifest=None, stem="my_cam", fetch=True):
    with mock.patch.object(registry, "fetch_manifest", return_value={**MANIFEST, **(manifest or {})}):
        return registry.check_entry(Path(f"{stem}.yaml"), {**ENTRY, **(entry or {})}, fetch)


class EntryTest(unittest.TestCase):
    def test_valid(self):
        self.assertEqual(check(), [])

    def test_rejected(self):
        for entry in ({"ref": "main"}, {"image": "ghcr.io/me/my-cam:1.0.0"}, {"manifest_path": "../x"}):
            with self.subTest(entry):
                self.assertTrue(check(entry, fetch=False))
        self.assertTrue(check(stem="other"))

    def test_manifest_must_match(self):
        self.assertTrue(check(manifest={"name": "other"}))
        self.assertTrue(check(manifest={"version": "1.0.1"}))
        self.assertTrue(check(manifest={"unknown_key": 1}))
        self.assertTrue(check(manifest={"docker_image": "ghcr.io/other/cam:1.0.0"}))


class ManifestTest(unittest.TestCase):
    def test_realsense_needs(self):
        extra = {"requires_ipc_host": True, "volumes": ["/dev:/dev"], "env": {"ROS_DOMAIN_ID": "0"}}
        self.assertEqual(vp.validate_data({**MANIFEST, **extra})[0], [])
        self.assertIn("host IPC", registry.permissions(extra))
        self.assertIn("/dev:/dev", registry.permissions(extra))


class DuplicateTest(unittest.TestCase):
    def errors(self, **other):
        return registry.duplicates([(Path("my_cam.yaml"), ENTRY), (Path("copy.yaml"), {**ENTRY, "name": "copy", **other})])

    def test_same_source_or_image(self):
        self.assertTrue(self.errors())
        self.assertTrue(self.errors(repository="https://github.com/me/fork"))
        self.assertEqual(self.errors(repository="https://github.com/me/two", image=f"ghcr.io/me/two@sha256:{SHA}"), [])

    def test_commit_ref_needs_no_matching_version(self):
        self.assertEqual(check({"ref": "d" * 40}), [])

    def test_repeated_usb_id(self):
        self.assertTrue(check(manifest={"supported_ids": [["1", "2"], ["1", "2"]]}))


class SnapshotTest(unittest.TestCase):
    def snapshot(self, entry, previous):
        with mock.patch.object(registry, "fetch_manifest", return_value={**MANIFEST, "requires_privileged": True}):
            return registry.snapshot([entry], previous, fetch=True)[0]["manifest"]

    def test_unchanged_entry_keeps_the_reviewed_manifest(self):
        previous = [{**ENTRY, "manifest": MANIFEST}]
        self.assertNotIn("requires_privileged", self.snapshot(ENTRY, previous))

    def test_changed_entry_is_fetched_again(self):
        previous = [{**ENTRY, "manifest": MANIFEST}]
        changed = {**ENTRY, "image": "ghcr.io/me/my-cam@sha256:" + "c" * 64}
        self.assertIn("requires_privileged", self.snapshot(changed, previous))


if __name__ == "__main__":
    unittest.main()
