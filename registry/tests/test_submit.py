import sys
import unittest
import urllib.parse
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import submit  # noqa: E402
import validate_plugin as vp  # noqa: E402

from test_registry import ENTRY, MANIFEST  # noqa: E402


class SubmitTest(unittest.TestCase):
    def test_template_is_valid(self):
        self.assertEqual(vp.validate_file(ROOT / "template/manifest.yaml"), ([], []))

    def test_link_carries_a_valid_entry(self):
        entry = submit.build_entry(MANIFEST, "me/my-cam", "v1.0.0", ENTRY["image"], "manifest.yaml")
        self.assertEqual(submit.check(entry, MANIFEST), [])
        url = submit.new_file_url("o/reg", "main", "my_cam", yaml.safe_dump(entry))
        query = urllib.parse.parse_qs(urllib.parse.urlsplit(url).query)
        self.assertEqual(query["filename"], ["registry/plugins/my_cam.yaml"])
        self.assertEqual(yaml.safe_load(query["value"][0]), entry)


if __name__ == "__main__":
    unittest.main()
