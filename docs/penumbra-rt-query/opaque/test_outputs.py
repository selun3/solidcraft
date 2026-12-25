"""No device or image decoder needed for these contract tests."""
import json
from pathlib import Path
import tempfile
import unittest
from zipfile import ZipFile

from check_outputs import verify_frame
from dense import SHOT, document, generate


class Outputs(unittest.TestCase):
    def test_exact_inputs(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp) / "matrix"
            self.assertEqual(generate(directory, "outputs"), {
                "landscape.sc": "731655f56d69e636547de3d91d5d027a904110c4fff6db9c41ca49265799b6a7",
                "portrait.sc": "7249917a2662ca6419f3437a5cbd147679f272b5488e54a3b2ba85292de8697f",
                "square.sc": "7f5db901b0315437162273ba9e1d3b4f0b4257f4bbb6fcecfa4cb8b8c64f97b2",
                "opaque.sc": "dcda57a07468ab79a15922d9d28ebb3f796c8faf02d442b4ab0e0c5db94f725b",
            })
            for path in directory.glob("*.sc"):
                with ZipFile(path) as archive:
                    doc = json.loads(archive.read("document.json"))
                shot = doc["render"]["setups"][SHOT]
                self.assertTrue(shot["job"]["options"]["linear_exr"])
                shot.update(width=640, height=400)
                shot["job"]["options"]["linear_exr"] = False
                shot["job"]["transparent_background"] = False
                self.assertEqual(doc, json.loads(json.dumps(document("mosaic"))))

    def setUp(self):
        self.shot = document("landscape", "outputs")["render"]["setups"][SHOT]
        request = {k: self.shot[k] for k in ("camera", "width", "height", "background")}
        request["transparent_background"] = True
        self.pre = dict(request=request, resolved=dict(profile=dict(mode="final")),
                        transparency="coverage_alpha", options=dict(self.shot["job"]["options"]))
        self.frame = dict(executor="wavefront-v2-experimental", png_sha256="b"*64,
                          width=960, height=540, alpha="straight")
        self.master = dict(encoding="scene_linear_srgb_d65", alpha="coverage_premultiplied",
                           bytes=64, sha256="d"*64)
        self.data = dict(preflight=self.pre, export=dict(frame=self.frame, linear_master=self.master))

    def test_wrong_output(self):
        self.assertEqual(verify_frame(self.data, self.shot, "b"*64), self.master)
        for name in ("opaque", "portrait", "square"):
            shot = document(name, "outputs")["render"]["setups"][SHOT]
            with self.assertRaises(ValueError):
                verify_frame(self.data, shot, "b"*64)

    def test_wrong_parameters_or_export(self):
        for target, key, value in [(self.pre["request"], "camera", {}), (self.pre["options"], "samples", 4),
                                   (self.frame, "png_sha256", "d"*64), (self.frame, "executor", "cpu"),
                                   (self.master, "alpha", "straight"), (self.master, "bytes", 0)]:
            old, target[key] = target[key], value
            with self.assertRaises(ValueError):
                verify_frame(self.data, self.shot, "b"*64)
            target[key] = old
