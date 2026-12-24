"""Generate a closed ring immersed in a second dielectric, in either body order."""
import argparse
import json
from pathlib import Path
import subprocess


def generate(cli, root, reverse=False, triple=False):
    root.mkdir()
    shot = "Optics | Penumbra"
    camera = dict(target=[0, 0, 0], yaw=.012, pitch=.28, distance=140, fov=.6)
    options = dict(samples=16, max_depth=12, seed=2026, denoise=False)
    setup = dict(width=640, height=400, camera=camera, job=dict(method="gpu_path", options=options))
    bodies = [("Outer", "solid.sphere", dict(radius=34), 1.33),
              ("Ring", "solid.torus", dict(major=21, minor=7), 1.48)]
    if triple:
        bodies.insert(0, ("Jacket", "solid.sphere", dict(radius=38), 1.15))
    if reverse:
        bodies.reverse()
    write_scene(cli, root, shot, setup, bodies)


def write_scene(cli, root, shot, setup, bodies, absorption=None):
    steps = [dict(command=cmd, params=dict(body_name=name, operation="new", **params))
             for name, cmd, params, _ in bodies]
    steps.append(dict(command="render.settings.set", params=dict(name=shot, set=setup)))
    (root / "model.json").write_text(json.dumps(dict(commands=steps)))
    subprocess.run([cli, "run", "model.json", "--param-check", "strict", "--quiet",
                    "--save", "blank.sc"], cwd=root, check=True, timeout=90)

    def cmd(source, key, params, *args):
        return json.loads(subprocess.check_output([cli, "exec", "--in", source, *args, key,
                                                   json.dumps(params)], cwd=root, timeout=90))

    source = "blank.sc"
    for idx, (name, _, _, ior) in enumerate(bodies):
        rev = cmd(source, "document.inspect", {})["revision"]
        dest = "nested.sc" if idx + 1 == len(bodies) else f"partial-{idx}.sc"
        optics = dict(ior=ior, boundary="closed_mesh")
        if absorption is not None:
            optics["absorption_per_mm"] = absorption[idx]
        cmd(source, "render.optics.bind", dict(name=shot, body_index=idx, body_name=name,
            expected_revision=rev, optics=optics), "--save", dest)
        source = dest


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--reverse", action="store_true")
    parser.add_argument("--triple", action="store_true")
    args = parser.parse_args()
    generate(args.cli.resolve(), args.directory.resolve(), args.reverse, args.triple)
