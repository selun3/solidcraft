"""CPU checks for geometry and camera coverage before Final tessellation."""
import itertools
import json
import math
from pathlib import Path
import tempfile
import unittest
from zipfile import ZipFile

from silhouette import generate, SHOT


EXPECTED = {
    "backstop": "5e6c489e41a33097a3d7b7451ab9d36854b543bb886affade268ddb9fa46e58a",
    "backstop-far": "cbb06575536bd011b2d9b4c900c5d4fba8242954e372ad21d5d20ede9d756817",
    "backstop-mirror": "304a5a3cf7406a22484661109f7a566422591c33da6ab81c2e93cc70d651dc4f",
}


class SilhouetteTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        directory = Path(tmp.name) / "scenes"
        self.assertEqual(generate(directory), EXPECTED)
        self.docs = []
        for key in EXPECTED:
            with ZipFile(directory / f"{key}.sc") as archive:
                self.assertIsNone(archive.testzip())
                self.docs.append(json.loads(archive.read("document.json")))

    def test_two_independent_air_boundaries(self):
        for doc in self.docs:
            shot = doc["render"]["setups"][SHOT]
            self.assertFalse(shot["job"]["options"]["nested_media"])
            front, rear = doc["features"]
            self.assertEqual(front["axis"], [0, 0, 1])
            self.assertEqual(rear["axis"], [0, 1, 0])
            self.assertEqual(rear["base"][1] - float(front["radius"]), 2)
            for feature, binding in zip(doc["features"], shot["optics"], strict=True):
                self.assertEqual(binding["optics"]["boundary"], "closed_mesh")
                self.assertEqual(feature["body_names"], [binding["target"]["definition"]])
                self.assertEqual(feature["id"], binding["target"]["feature"])

    def test_foreground_straddles_view_and_rear_covers_both_sides(self):
        for doc in self.docs:
            front, rear = doc["features"]
            cam = doc["render"]["setups"][SHOT]["camera"]
            x, _, _ = cam["target"]
            d, slope = cam["distance"], math.tan(cam["fov"] / 2)
            self.assertAlmostEqual(d * slope, 40 * math.tan(0.006), places=12)
            # In XY, the infinite primary line is X = x + m * (Y + d).
            # Its closest distance to the cylinder axis determines a side hit.
            columns = []
            for i in range(96):
                m = ((i + 0.5) / 48 - 1) * slope
                columns.append(abs(x + m*d) / math.hypot(1, m) < float(front["radius"]))
            self.assertEqual(sum(columns), 48)
            self.assertEqual(columns[0], x > 0)
            self.assertLess((d + 12) * slope, 6)  # vertical range inside the front caps
            # All unbent frustum corners are inside both convex rear disks.
            a, b, z = rear["base"]
            for y in (b, b + float(rear["height"])):
                r = (d + y) * slope
                for u, v in itertools.product((-r, r), repeat=2):
                    self.assertLess(math.hypot(x + u - a, v - z), float(rear["radius"]))
