import struct
import tempfile
from pathlib import Path
import unittest

from unpack_sidecar import extract, HIT


class Capture(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = root = Path(tmp.name)
        for name in ("source.wgsl", "probe.wgsl", "lights.bin"):
            (root / name).write_bytes(b"fixture")
        (root / "layout.txt").write_text("2 3 2 1 128 1")
        (root / "geometry.bin").write_bytes(bytes(144))
        (root / "nodes.bin").write_bytes(bytes(32))
        raw = bytearray(struct.pack("<3I", 2, 1, 0))
        for index in (0xFFFFFFFF, 0xFFFFFFFB):
            ray = bytearray(144)
            struct.pack_into("<f", ray, 16, 1.0)
            struct.pack_into("<I", ray, 116, index)
            raw += ray
        raw += bytes(288)
        raw += struct.pack("<8f", 1, 65535, 65535, 0, 0, 1, 1, 2)
        raw += struct.pack("<8f", 4, 0, 0, 1, 2, 0, 2, 2)
        raw += bytes(112) + struct.pack("<4I", 2, 1, 42, 2)
        self.raw = raw
        (root / "dispatch.bin").write_bytes(raw)

    def test_queue_and_sentinels(self):
        self.assertEqual(extract(self.root)["rays"], 2)
        rays = (self.root / "before.bin").read_bytes()
        self.assertEqual([struct.unpack_from("<I", rays, i*144+116)[0] for i in (0, 1)], [0xFFFFFFFB, 0xFFFFFFFF])
        self.assertEqual(list(HIT.iter_unpack((self.root / "reference.bin").read_bytes())),
                         [(1, 0xFFFFFFFF, 0, 1), (4, 0, 131073, 2)])

    def test_preserve_sky_and_reject_invalid_bindings(self):
        path = self.root / "environment.bin"
        header = struct.pack("<4I4f", 1, 1, 1, 0, 1, 0, 0.62, 0)
        texel = struct.pack("<5f3I", 1, 2, 3, 0.125, 1, 0, 0, 0)
        path.write_bytes(header + texel)
        with self.assertRaises(ValueError):
            extract(self.root)
        (self.root / "source.wgsl").write_text("const HDR_ENABLED: bool = true;\n@group(0) @binding(8) var<storage,read> hdr_map: HdrMap;")
        for bad in (header, header + texel[:-1], header + texel[:20] + struct.pack("<3I", 1, 0, 0)):
            path.write_bytes(bad)
            with self.assertRaises(ValueError):
                extract(self.root)
        path.write_bytes(header + texel)
        result = extract(self.root)
        self.assertIn("environment.bin", result["sha256"])
        self.assertEqual(result["environment"]["binding"], 8)
        self.assertAlmostEqual(result["environment"]["intensity"], 0.62)
        path.unlink()
        with self.assertRaises(ValueError):
            extract(self.root)

    def test_bad_dispatch(self):
        for offset in (4, 12+576+24, len(self.raw)-4):
            damaged = self.raw.copy()
            struct.pack_into("<I", damaged, offset, 0)
            (self.root / "dispatch.bin").write_bytes(damaged)
            with self.assertRaises(ValueError):
                extract(self.root)
        (self.root / "dispatch.bin").write_bytes(self.raw[:-4])
        with self.assertRaises(ValueError):
            extract(self.root)
