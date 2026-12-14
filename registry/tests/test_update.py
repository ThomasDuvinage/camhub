import sys
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import registry  # noqa: E402
import update  # noqa: E402

from test_registry import ENTRY, MANIFEST  # noqa: E402


class UpdateTest(unittest.TestCase):
    def test_newest_tag(self):
        tags = ["v1.0.0", "v1.2.0", "v1.10.0", "v2.0.0-rc1", "latest"]
        self.assertEqual(update.newest_tag(tags, "v1.0.0"), "v1.10.0")
        self.assertIsNone(update.newest_tag(tags, "v1.10.0"))

    def test_repository_of(self):
        self.assertEqual(registry.repository_of("host:5000/me/cam:1.0"), "host:5000/me/cam")
        self.assertEqual(registry.repository_of(ENTRY["image"]), "ghcr.io/me/my-cam")

    def run_update(self, **manifest):
        with mock.patch.object(update, "remote_tags", return_value=["v1.1.0"]), \
             mock.patch.object(update, "digest", return_value="sha256:" + "b" * 64), \
             mock.patch.object(registry, "fetch_manifest", return_value={**MANIFEST, **manifest}):
            return update.update(ENTRY)

    def test_update(self):
        new, _ = self.run_update(version="1.1.0", docker_image="ghcr.io/me/my-cam:1.1.0")
        self.assertEqual(new["ref"], "v1.1.0")
        self.assertEqual(new["image"], "ghcr.io/me/my-cam@sha256:" + "b" * 64)

    def test_update_refused(self):
        with self.assertRaises(ValueError):
            self.run_update()  # version still 1.0.0
        with self.assertRaises(ValueError):
            self.run_update(version="1.1.0", docker_image="ghcr.io/evil/cam:1.1.0")


if __name__ == "__main__":
    unittest.main()
