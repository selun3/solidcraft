"""CPU-only checks. SHA-256 values identify the original Final inputs."""
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from zipfile import ZipFile

from generate import SHOT, generate


EXPECTED = {
    "axial": "825bff7263bd665e3fa3a394a9c5b0ef791b38306d2decf882d38570b812615d",
    "cross": "7a3ea4c27511530d5628c0d093cef5ccd69ab08825b8279416719c722f531e2b",
    "inner": "bed3495888c648be6254134387298cf8bcc0b3f1bc12dd5e7fd6a5be53e62d89",
    "near": "28c43c8491b8595c4704170be6374da85da6e16954c993be197ecfd0cc1886a3",
    "outer": "fc16c0b5a69c24a442ab1a4f62d622b320b9cb1d90bec81434e1037f6c0c4060",
    "refract": "58f66a9584809798e7323819d34e4af58e9917661f4e4044dbf20fcbc0419d70",
    "separated": "82d9d44b53963f5d44ea28422023b971e4e44cff168724f24b2430a796a32be2",
    "tangent": "fd1b5c76090cdbf274a9a390a5f252184b072f176b741b994af13af9a2d27be7",
    "touch": "5b15202e3c3d11a7fd354e15c960cbfb829117484048d8f66b3fa215d82054ce",
}
LINEAR = "3aa6d6330831f4b3e738e23d2bf6af87c6535b2372d975498b97d27867dfe1fe"


class OpticalTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name) / "scenes"

    def scene(self, name):
        with ZipFile(self.directory / f"{name}.sc") as archive:
            self.assertIsNone(archive.testzip())
            self.assertEqual(archive.namelist(), ["document.json", "container.json"])
            return json.loads(archive.read("document.json"))

    def test_original_inputs_and_no_overwrite(self):
        self.assertEqual(generate(self.directory), EXPECTED)
        self.assertEqual(len(list(self.directory.iterdir())), 9)
        with self.assertRaises(FileExistsError):
            generate(self.directory)
        for name, digest in EXPECTED.items():
            raw = (self.directory / f"{name}.sc").read_bytes()
            self.assertEqual(hashlib.sha256(raw).hexdigest(), digest)
            doc = self.scene(name)
            shot = doc["render"]["setups"][SHOT]
            self.assertEqual([(b["target"]["feature"], b["target"]["definition"]) for b in shot["optics"]],
                             [(f["id"], f["body_names"][0]) for f in doc["features"]])

    def test_optional_linear_copy(self):
        self.assertEqual(generate(self.directory, True), {**EXPECTED, "axial-linear": LINEAR})
        doc = self.scene("axial-linear")
        options = doc["render"]["setups"][SHOT]["job"]["options"]
        self.assertIs(options["linear_exr"], True)
        options["linear_exr"] = False
        self.assertEqual(doc, self.scene("axial"))

    def test_boundary_brackets(self):
        generate(self.directory)
        for name, delta in zip(("inner", "tangent", "outer"), (-0.08, 0, 0.08)):
            doc = self.scene(name)
            target = doc["render"]["setups"][SHOT]["camera"]["target"]
            self.assertAlmostEqual(target[0] - float(doc["features"][0]["radius"]), delta)
        for name, gap in zip(("near", "separated", "touch", "cross"), (0.002, 0.030, 0, -0.025)):
            doc = self.scene(name)
            front, inside = (f["base"][1] for f in doc["features"])
            self.assertAlmostEqual(inside - front, gap)
            distance = doc["render"]["setups"][SHOT]["camera"]["distance"]
            guard = 8e-6 * (distance + front)
            self.assertEqual(0.001 < gap < guard, name == "near")
            self.assertEqual(gap > guard, name == "separated")
