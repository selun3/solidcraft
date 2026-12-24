import json
from pathlib import Path
import struct
import tempfile
import unittest

from queues import FAR, HIT, MAP, MISS, RAY, TRACE, digest, prepare, project, verify


class Queue(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.work = self.root / "work"
        self.geo = bytearray(288)
        struct.pack_into("<f", self.geo, 284, 1.)
        self.before = bytearray(432)
        self.pixel = struct.pack("<3I", 2, 0, 1)
        self.reference = TRACE.pack(FAR, MISS, 0, 1) + TRACE.pack(2., 1, 0, 2) + TRACE.pack(3., 0, 0, 3)
        for i in range(3):
            struct.pack_into("<f", self.before, 144*i+16, -1.)
            struct.pack_into("<I", self.before, 144*i+116, MISS)

    def save(self, bounce=0):
        blobs = dict(geometry=self.geo, before=self.before, reference=self.reference, pixel=self.pixel)
        manifest = dict(width=3, height=1, seed=3, sample=2, bounce=bounce, rays=3, triangles=2, sha256={})
        for name, blob in blobs.items():
            path = self.root / (name + ".bin")
            path.write_bytes(blob)
            manifest["sha256"][path.name] = digest(blob)
        (self.root / "manifest.json").write_text(json.dumps(manifest))

    def outputs(self, data):
        for name in ("bvh.bin", "scene.bin"):
            (self.work / name).write_bytes(data)

    def test_production_trace_byte_identity_is_separate_from_tolerance(self):
        self.save()
        prepare(self.root, self.work)
        (self.work/"scene.bin").write_bytes(HIT.pack(MISS, FAR, 0, 1)+HIT.pack(1, 2., 1, 2)+HIT.pack(0, 3., 1, 3))
        trace = self.work/"trace.bin"
        trace.write_bytes(self.reference)
        self.assertTrue(verify(self.root, self.work, True)["production_byte_identity"])
        trace.write_bytes(self.reference[:16]+TRACE.pack(2.00000024, 1, 0, 2)+self.reference[32:])
        result = verify(self.root, self.work, True)
        self.assertTrue(result["full_queue_matches"])
        self.assertFalse(result["production_byte_identity"])
        trace.write_bytes(self.reference[:16]+TRACE.pack(2., 1, 8, 2)+self.reference[32:])
        self.assertFalse(verify(self.root, self.work, True)["full_queue_matches"])

    def test_primary_misses_classes_and_distance(self):
        self.save()
        prepare(self.root, self.work)
        first = HIT.pack(MISS, FAR, 0, 1)
        second = HIT.pack(1, 2., 1, 2)
        last = HIT.pack(0, 3., 2, 3)
        self.outputs(first + second + last)
        self.assertTrue(verify(self.root, self.work)["full_queue_matches"])
        (self.work / "scene.bin").write_bytes(HIT.pack(1, 2., 1, 1)+HIT.pack(0, 2., 1, 2)+HIT.pack(0, 4., 1, 3))
        info = verify(self.root, self.work)
        self.assertFalse(info["full_queue_matches"])
        self.assertTrue(info["arms"]["bvh.bin"]["matches_submitted"])
        rt = info["arms"]["scene.bin"]
        self.assertEqual(rt["metrics"]["class_mismatch"], 2)
        self.assertEqual(rt["metrics"]["hit_miss_mismatch"], 1)
        self.assertEqual(rt["metrics"]["same_id_distance_outside_tolerance"], 1)
        self.assertEqual([x["pixel"] for x in rt["examples"]], [2, 0, 1])

    def test_secondary_preserves_slots_and_source(self):
        struct.pack_into("<I", self.before, 116, 0xfffffffb)
        struct.pack_into("<I", self.before, 144+116, 0)
        struct.pack_into("<4f", self.before, 144+96, .0001, 0., 0., -1.)
        struct.pack_into("<f", self.before, 144+140, 2.)
        self.save(1)
        info = prepare(self.root, self.work)
        self.assertEqual(info["exclusions"], {"volume_origin": 1})
        self.assertEqual(info["projected_flags"]["nonzero_medium"], 1)
        self.assertEqual(info["projected_flags"]["origin_low"], 1)
        self.assertEqual([row[8] for row in RAY.iter_unpack((self.work/"rays.bin").read_bytes())], [0, MISS])
        self.assertEqual(list(MAP.iter_unpack((self.work/"slots.bin").read_bytes())),
                         [(1, 2, 0xfffffffb, 0), (2, 0, 0, 1), (3, 1, MISS, 2)])
        self.outputs(HIT.pack(1, 2., 1, 1) + HIT.pack(0, 3., 2, 2))
        info = verify(self.root, self.work)
        self.assertTrue(info["arms"]["scene.bin"]["matches_submitted"])
        self.assertFalse(info["full_queue_matches"])
        self.outputs(HIT.pack(0, 2., 1, 1) + HIT.pack(0, 3., 2, 2))
        with self.assertRaisesRegex(ValueError, "invalid hit"):
            verify(self.root, self.work)

    def test_reject_stale_slots_and_input_changes(self):
        self.save()
        prepare(self.root, self.work)
        self.outputs(HIT.pack(MISS, FAR, 0, 1)*3)
        with self.assertRaisesRegex(ValueError, "stale output"):
            verify(self.root, self.work)
        (self.root/"before.bin").write_bytes(bytes(432))
        with self.assertRaisesRegex(ValueError, "hash mismatch"):
            project(self.root)
        self.pixel = bytes(12)
        self.save()
        with self.assertRaisesRegex(ValueError, "duplicate"):
            project(self.root)

    def test_nontriangle_targets_and_errors_never_pass(self):
        self.reference = TRACE.pack(2., 0xfffffe01, 0, 1)+TRACE.pack(FAR, MISS, 8, 2)+TRACE.pack(0., 0xfffffff1, 0, 3)
        self.save(1)
        info = prepare(self.root, self.work)
        self.assertEqual(info["reference_classes"], {"analytic": 1, "miss": 1, "reflector": 1})
        self.outputs(b"".join(HIT.pack(MISS, FAR, 0, i+1) for i in range(3)))
        result = verify(self.root, self.work)
        self.assertEqual(result["arms"]["scene.bin"]["metrics"]["disagreements"], 3)

    def test_hybrid_preserves_native_sentinels_and_requires_exact_hits(self):
        struct.pack_into("<I", self.before, 116, 0xfffffffb)
        self.save(2)
        info = prepare(self.root, self.work, hybrid=True)
        self.assertEqual(info["submitted"], 3)
        trace, hybrid, routes = (self.work / name for name in ("trace.bin", "hybrid.bin", "routes.bin"))
        for path in (trace, hybrid, routes):
            path.write_bytes(self.reference)
        with self.assertRaisesRegex(ValueError, "sentinel escaped"):
            verify(self.root, self.work, hybrid=True)
        def diagnostic(blob):
            routes.write_bytes(TRACE.pack(FAR, MISS, 0, 0x80000001)+blob[16:])
        diagnostic(self.reference)
        info = verify(self.root, self.work, hybrid=True)
        self.assertTrue(info["full_queue_matches"])
        self.assertEqual(info["routes"]["by_source"]["volume_origin->fallback"], 1)
        perturbed = self.reference[:16]+TRACE.pack(2.00000024, 1, 0, 2)+self.reference[32:]
        hybrid.write_bytes(perturbed)
        with self.assertRaisesRegex(ValueError, "route pass altered"):
            verify(self.root, self.work, hybrid=True)
        diagnostic(perturbed)
        result = verify(self.root, self.work, hybrid=True)
        self.assertFalse(result["full_queue_matches"])
        self.assertTrue(result["arms"]["hybrid.bin"]["matches_submitted"])
