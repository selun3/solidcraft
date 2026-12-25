"""Standard-library tests with synthetic CLI receipts."""
import hashlib
import json
from pathlib import Path
import struct
import tempfile
import unittest
from zipfile import ZipFile
import zlib

import opaque


def png(value):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", 320, 192, 8, 6, 0, 0, 0)
    row = b"\0" + bytes([value, 1, 2, 255])*320
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
            + chunk(b"IDAT", zlib.compress(row*192)) + chunk(b"IEND", b""))


def result(directory, doc, arm, image):
    path = directory / doc["name"] / arm
    shot = doc["render"]["setups"][opaque.SHOT]
    triangles = 12*len(doc["features"])
    pre = dict(request={k: shot[k] for k in ("camera", "width", "height")},
               options=shot["job"]["options"], admission=dict(triangles=triangles),
               resolved=dict(profile=dict(mode="final")), environment=None)
    frame = dict(job=1, executor="wavefront-v2-experimental", png_bytes=len(image),
                 width=320, height=192, png_sha256=hashlib.sha256(image).hexdigest())
    export = dict(format="png", bytes=len(image), job=1, frame=frame)
    path.with_suffix(".json").write_text(json.dumps(dict(preflight=pre, export=export)))
    path.with_suffix(".png").write_bytes(image)
    line = f"PERF_ROUTE,rt_query,triangles={triangles},pack_build_fence_us=2,setup_us=4,traversal=leaves"
    path.with_suffix(".log").write_text("" if arm == "00-A" else line)


class OpaqueTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.pins = dict(inputs={name+".sc": value for name, value in opaque.PINS.items()},
                         exe={key: key.lower()*64 for key in "ABC"},
                         b={"rt_leaves.wgsl": "1"*64}, c={"rt_leaves.wgsl": "2"*64})
        (self.root / "receipts.json").write_text(json.dumps(self.pins))
        self.docs = list(opaque.studies())
        for i, doc in enumerate(self.docs):
            (self.root / doc["name"]).mkdir()
            image = png(i)
            for arm in opaque.ARMS:
                result(self.root, doc, arm, image)

    def test_pinned_inputs_and_matching_outputs(self):
        scenes = self.root / "scenes"
        self.assertEqual(opaque.generate(scenes), opaque.PINS)
        for doc in self.docs:
            with ZipFile(scenes / (doc["name"]+".sc")) as archive:
                self.assertEqual(json.loads(archive.read("document.json")), doc)
        self.assertEqual(set(opaque.compare(self.root)), set(opaque.PINS))

    def test_drift_with_consistent_receipt(self):
        result(self.root, self.docs[2], "02-C", png(19))
        with self.assertRaisesRegex(ValueError, "PNG drift in depth2"):
            opaque.compare(self.root)

    def test_static_reference(self):
        for arm in opaque.ARMS:
            result(self.root, self.docs[4], arm, png(0))
        with self.assertRaisesRegex(ValueError, "static depth"):
            opaque.compare(self.root)

    def test_wrong_route_or_fallback(self):
        path = self.root / "depth0/01-B.log"
        line = path.read_text()
        for bad in ("", line.replace("leaves", "triangles"), line+"\nPERF_ROUTE,rt_fallback,test"):
            path.write_text(bad)
            with self.assertRaisesRegex(ValueError, "expected one leaf route"):
                opaque.compare(self.root)

    def test_changed_seed(self):
        path = self.root / "depth0/02-C.json"
        data = json.loads(path.read_bytes())
        data["preflight"]["options"]["seed"] += 1
        path.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError, "camera or options"):
            opaque.compare(self.root)

    def test_duplicate_shader(self):
        self.pins["b"] = self.pins["c"]
        with self.assertRaisesRegex(ValueError, "repeated"):
            opaque.check_pins(self.pins)

    def test_truncated_image(self):
        (self.root / "depth0/00-A.png").write_bytes(png(0)[:-1])
        with self.assertRaisesRegex(ValueError, "inconsistent PNG"):
            opaque.compare(self.root)


if __name__ == "__main__":
    unittest.main()
