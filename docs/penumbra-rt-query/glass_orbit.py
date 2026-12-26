"""Generate and validate the two-body optics variant of the native orbit."""
import hashlib
import json
import re
import struct
import subprocess

from compare_video import require

BODIES = (("Amber", -31, 3, [.009, .038, .088]), ("Cyan", 31, -3, [.088, .038, .009]))


def fixture():
    scene = [["solid.torus", dict(major=21, minor=7, center=[0, y, z], operation="new", body_name=name)]
             for name, y, z, _ in BODIES]
    keys = [dict(at=t, camera=dict(target=[0, 0, 0], distance=180., yaw=yaw, pitch=.115, fov=.74))
            for t, yaw in [(0., -1.22), (.5, .07), (1., 1.22)]]
    options = dict(samples=16, max_depth=12, seed=2026, denoise=False, linear_exr=False)
    shot = dict(width=1280, height=720, mode="final", camera=keys[0]["camera"].copy(),
                job=dict(method="gpu_path", options=options))
    # Resolve each revision on the client immediately before applying the binding.
    return scene + [
        ["motion.study", dict(name="Orbit", steps=6, keys=[], camera_keys=keys)],
        ["render.settings.set", dict(name="Optics", set=shot)],
    ] + [
        ["render.optics.bind", dict(name="Optics", body_index=i, body_name=name,
                                    expected_revision="$current_revision",
                                    optics=dict(ior=1.48, boundary="closed_mesh", absorption_per_mm=rgb))]
        for i, (name, _, _, rgb) in enumerate(BODIES)
    ]


def check_scene(folder):
    commands = fixture()
    require(json.loads((folder/"scene.json").read_bytes()) == commands[:2], "different solid commands")
    bodies = json.loads((folder/"render-scene.json").read_bytes())["bodies"]
    require(len(bodies) == 2, "wrong population")
    study = commands[2][1]
    for key in study["camera_keys"]:
        key["camera"].update(up="z", roll=0.)
    actual, = json.loads((folder/"study.json").read_bytes())["studies"]
    require(all(actual[k] == v for k, v in study.items()), "wrong camera study")
    shot = commands[3][1]["set"]
    shot["camera"].update(up="z", roll=0.)
    shot.update(backend="builtin", background=[236, 240, 245], environment_intensity=1.,
                environment_rotation=0., exposure_ev=0., format="png", optics=[])
    shot["job"]["transparent_background"] = False
    shot["job"]["options"].update(nested_media=False, tone_map="reinhard", transmission_samples=1)
    for i, body in enumerate(bodies):
        binding = commands[4+i][1]
        target = body["stable_target"]
        require(body["triangles"] == 4096 and body["ordinal"] == i and body["opacity"] == 1
                and target["definition"] == body["name"] == binding["body_name"], "wrong optical body")
        optics = dict(binding["optics"], shadow_transmission=False, subsurface=None, thickness_mm=0.)
        shot["optics"].append(dict(target=target, optics=optics))
    require(json.loads((folder/"setup.json").read_bytes()) == shot, "wrong optical shot")


def pipe_frames(path, sizes):
    """Match the six logged payload lengths to six distinct PNGs before H.264."""
    require(len(sizes) == 6 and min(sizes) > 0 and sum(sizes) == path.stat().st_size <= 40*1024*1024,
            "unexpected PNG stream size")
    packets = []
    with path.open("rb") as stream:
        for size in sizes:
            frame = stream.read(size)
            require(frame.startswith(b"\x89PNG\r\n\x1a\n") and frame.endswith(b"\0\0\0\0IEND\xaeB\x60\x82")
                    and frame[16:24] == struct.pack(">II", 1280, 720), "bad PNG boundary or dimensions")
            packets.append(hashlib.sha256(frame).hexdigest())
        require(not stream.read(1), "trailing payload")
    require(len(set(packets)) == 6, "repeated PNG")
    raw = subprocess.check_output([
        "ffmpeg", "-nostdin", "-v", "error", "-xerror", "-hwaccel", "none", "-threads", "1",
        "-f", "image2pipe", "-c:v", "png", "-i", str(path.resolve(strict=True)), "-map", "0:v:0",
        "-fps_mode", "passthrough", "-pix_fmt", "rgba", "-f", "framehash", "-hash", "sha256", "-"
    ], timeout=60, stderr=subprocess.PIPE, text=True)
    pixels = []
    for line in raw.splitlines():
        if line.startswith("#"):
            continue
        row = [v.strip() for v in line.split(",")]
        require(len(row) == 6 and row[0] == "0" and int(row[4]) == 1280*720*4
                and re.fullmatch("[a-f0-9]{64}", row[5]), "unexpected RGBA frame")
        pixels.append(row[5])
    require(len(pixels) == len(set(pixels)) == 6, "missing or repeated RGBA frame")
    return dict(png_sha256=packets, rgba_sha256=pixels)
