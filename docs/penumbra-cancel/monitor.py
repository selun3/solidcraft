"""Sample AMDGPU client residency in KiB on the host monotonic clock."""
import argparse
import json
from pathlib import Path
import time


def clients(records, pci):
    found = {}
    for body in records:
        fields = dict((k, v.strip()) for k, sep, v in
                      (line.partition(':') for line in body.splitlines()) if sep)
        if fields.get('drm-driver') != 'amdgpu' or fields.get('drm-pdev') != pci:
            continue
        key = fields['drm-client-id']
        value = fields['drm-resident-vram']
        if value != '0' and not value.endswith(' KiB'):
            raise ValueError(value)
        found[key] = {'drm-resident-vram': int(value.split()[0])}
    if not found:
        raise ValueError('no matching clients')
    return found


def records(pid):
    for fd in (Path('/proc') / str(pid) / 'fdinfo').iterdir():
        try:
            yield fd.read_text()
        except FileNotFoundError:
            continue


def sample(pid, pci):
    data = clients(records(pid), pci)
    return dict(observed_ns=time.monotonic_ns(), clients=data)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('pid', type=int)
    parser.add_argument('pci')
    args = parser.parse_args()
    while True:
        print(json.dumps(sample(args.pid, args.pci)), flush=True)
        time.sleep(.01)
