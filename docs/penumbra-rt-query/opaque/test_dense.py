"""CPU checks for archive identity, separation and orthographic framing."""
import hashlib
import itertools
import json
import math
from pathlib import Path
import tempfile
import unittest
from zipfile import ZipFile

from dense import generate, SHOT

EXPECTED = {
    "mosaic.sc": "e33ead56e80267ca19ecd3bcfc4afc798af432ac59fb6c94a75314874dd4e009",
    "overlap.sc": "57dc2c75129b7f0f8750fd3c360f613a4b4f0e16db8dbaa5a483525c81f0ea91",
}


class DenseTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name) / "scenes"
        self.digests = generate(self.directory)

    def test_original_inputs(self):
        self.assertEqual(self.digests, EXPECTED)
        with self.assertRaises(FileExistsError):
            generate(self.directory)
        for name, digest in EXPECTED.items():
            path = self.directory / name
            self.assertEqual(hashlib.sha256(path.read_bytes()).hexdigest(), digest)
            with ZipFile(path) as archive:
                self.assertIsNone(archive.testzip())
                self.assertEqual(archive.namelist(), ["document.json", "container.json"])

    def test_layouts(self):
        for name, layers in (("mosaic.sc", 1), ("overlap.sc", 2)):
            with ZipFile(self.directory / name) as archive:
                doc = json.loads(archive.read("document.json"))
            shot = doc["render"]["setups"][SHOT]
            self.assertNotIn("optics", shot)
            cam = shot["camera"]
            half = 0.4 * cam["distance"]
            s, c = math.sin(cam["pitch"]), math.cos(cam["pitch"])
            centers = [f["center"] for f in doc["features"]]
            self.assertEqual(len(centers), 24)
            self.assertEqual(len({z for x, y, z in centers}), layers)
            for feature in doc["features"]:
                body = doc["appearances"]["bodies"][feature["body_names"][0]]
                self.assertEqual(body["opacity"], 1)
                # The ring fits inside a radius 28 disk extruded +/-7 mm along Z.
                x, y, z = feature["center"]
                self.assertLess(abs(x) + 28, half * shot["width"] / shot["height"])
                self.assertLess(abs(s*y + c*z) + 28*s + 7*c, half)
            for (x, y, z), (a, b, d) in itertools.combinations(centers, 2):
                self.assertTrue(math.hypot(a-x, b-y) > 56 or abs(d-z) > 14)
