"""Generate four editable torus views for the same-shell replay audit."""
import argparse
import json
from pathlib import Path
import subprocess


def generate(cli, root):
    root.mkdir()
    shot = "Optics | Penumbra"
    camera = dict(target=[0, 0, 0], yaw=0, pitch=.12, distance=125, fov=.55)
    options = dict(samples=16, max_depth=12, seed=2026, denoise=False)
    setup = dict(width=640, height=400, camera=camera, job=dict(method="gpu_path", options=options))
    steps = [dict(command="solid.torus", params=dict(body_name="Ring", major=21, minor=7)),
             dict(command="render.settings.set", params=dict(name=shot, set=setup))]
    (root / "ring.json").write_text(json.dumps(dict(commands=steps)))
    subprocess.run([cli, "run", "ring.json", "--param-check", "strict", "--quiet",
                    "--save", "blank.sc"], cwd=root, check=True, timeout=90)

    def cmd(source, key, params, *args):
        return json.loads(subprocess.check_output([cli, "exec", "--in", source, *args, key,
                                                   json.dumps(params)], cwd=root, timeout=90))

    rev = cmd("blank.sc", "document.inspect", {})["revision"]
    optics = dict(ior=1.48, boundary="closed_mesh")
    cmd("blank.sc", "render.optics.bind", dict(name=shot, body_index=0, body_name="Ring",
                                              expected_revision=rev, optics=optics), "--save", "ring.sc")
    for tag, pitch in [("low", .001), ("high", .28), ("edge", 0.)]:
        view = dict(camera, pitch=pitch, yaw=.012)
        cmd("ring.sc", "render.settings.set", dict(name=shot, set=dict(camera=view)),
            "--save", tag + ".sc")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    generate(args.cli.resolve(), args.directory.resolve())
