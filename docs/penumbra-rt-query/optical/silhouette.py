"""Probe a curved silhouette in front of a second, disjoint glass body."""
import argparse
import copy
from pathlib import Path

from generate import SHOT, document, write


# Match the nominal target-plane half-width of the existing tangent study.
# 2 atan(40 tan(0.012 / 2) / 4096), pinned for reproducible JSON.
FAR_FOV = 0.00011718890613613502
CASES = {
    "backstop": (1, 40.0, 0.012),
    "backstop-far": (1, 4096.0, FAR_FOV),
    "backstop-mirror": (-1, 4096.0, FAR_FOV),
}


def scene(name, side, distance, fov):
    doc = document(name, ior=1.474, edge=side * 12.0)
    shot = doc["render"]["setups"][SHOT]
    shot["camera"].update(distance=distance, fov=fov)
    # Sensitize short grazing paths to loss of the foreground interface.
    shot["optics"][0]["optics"]["absorption_per_mm"] = [0.35, 0.012, 0.025]

    # Front cylinder extends to Y=12. The second cylinder starts at Y=14.
    # Offset its axis so the central ray avoids the cap's center.
    rear = copy.deepcopy(doc["features"][0])
    rear.update(id=2, name="Cylinder2", body_names=["Rear"], requested_body_names=["Rear"],
                param_names=["d3", "d4"], radius="8", axis=[0.0, 1.0, 0.0],
                base=[side * 10.0, 14.0, -1.0])
    doc["features"].append(rear)
    doc["next_id"] = 3
    binding = copy.deepcopy(shot["optics"][0])
    binding["target"].update(feature=2, definition="Rear")
    binding["optics"].update(ior=1.33, absorption_per_mm=[0.01, 0.035, 0.18])
    shot["optics"].append(binding)
    return doc


def generate(directory):
    directory.mkdir(mode=0o700)
    return {name: write(directory / f"{name}.sc", scene(name, *params)) for name, params in CASES.items()}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="new directory for the three synthetic scenes")
    for key, digest in generate(parser.parse_args().directory).items():
        print(f"{digest}  {key}.sc")
