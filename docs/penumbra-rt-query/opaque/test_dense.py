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

    def test_large_changes_only_resolution_and_samples(self):
        large = self.directory.parent / "large"
        self.assertEqual(generate(large, "large"), {
            "mosaic.sc": "ef0ab3a0ccf23c0a0ba3f8bcca2b2363abef5b8b8dd8744aee62dd7471dd42f1",
            "overlap.sc": "f453d5f9c95be2675285fa136f91ce07c623e60d6f3d373469ad2c90cbc3917c",
        })
        for name in EXPECTED:
            with ZipFile(self.directory / name) as original, ZipFile(large / name) as other:
                doc = json.loads(original.read("document.json"))
                shot = doc["render"]["setups"][SHOT]
                shot.update(width=1600, height=1000)
                shot["job"]["options"]["samples"] = 32
                self.assertEqual(doc, json.loads(other.read("document.json")))

    def test_uhd_linear_master(self):
        uhd = self.directory.parent / "uhd"
        self.assertEqual(generate(uhd, "uhd"), {
            "dense.sc": "7f47aae854ed6b3d1fd3b2db97064b71aa57ae6564a00a0fb426180b41201aed",
        })
        with ZipFile(uhd / "dense.sc") as archive:
            shot = json.loads(archive.read("document.json"))["render"]["setups"][SHOT]
        self.assertEqual((shot["width"], shot["height"]), (3840, 2160))
        opts = shot["job"]["options"]
        self.assertTrue(opts["linear_exr"])
        self.assertFalse(opts["denoise"])
        self.assertEqual((opts["samples"], opts["max_depth"], opts["seed"]), (4, 8, 2026))

    def test_layouts(self):
        uhd = self.directory.parent / "uhd"
        generate(uhd, "uhd")
        for path, count, layers in ((self.directory / "mosaic.sc", 24, 1),
                                    (self.directory / "overlap.sc", 24, 2),
                                    (uhd / "dense.sc", 30, 2)):
            with ZipFile(path) as archive:
                doc = json.loads(archive.read("document.json"))
            shot = doc["render"]["setups"][SHOT]
            self.assertNotIn("optics", shot)
            cam = shot["camera"]
            half = 0.4 * cam["distance"]
            s, c = math.sin(cam["pitch"]), math.cos(cam["pitch"])
            centers = [f["center"] for f in doc["features"]]
            self.assertEqual(len(centers), count)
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
