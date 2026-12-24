"""Describe sampled returns to the original client residency before retry."""
import json
from pathlib import Path
import sys


def analyze(rows, events):
    times = [r['observed_ns'] for r in rows]
    if len(times) < 2 or not events:
        raise ValueError('incomplete recording')
    gaps = [b-a for a, b in zip(times, times[1:])]
    if min(gaps) <= 0 or max(gaps) > 50_000_000:
        raise ValueError('invalid sampling interval')
    ids = sorted(rows[0]['clients'])
    if len(ids) != 1 or any(sorted(r['clients']) != ids for r in rows):
        raise ValueError('requires one stable DRM client')
    values = [r['clients'][ids[0]]['drm-resident-vram'] for r in rows]
    first = events[0]['before_ns']
    initial = {v for t, v in zip(times, values) if first-10**9 <= t < first}
    if len(initial) != 1 or first-times[0] < 500_000_000:
        raise ValueError('missing stable baseline')
    idle = initial.pop()
    result = []
    end = first
    for event in events:
        before, press, retry = (event[k] for k in ('before_ns','press_ns','retry_press_ns'))
        if not end <= before < press < retry <= times[-1]:
            raise ValueError('invalid event order')
        end = retry
        active = [v for t,v in zip(times, values) if max(before, press-10**8) <= t < press]
        after = [(t,v) for t,v in zip(times, values) if press <= t < retry]
        if not active or not after or retry-press < 10**9:
            raise ValueError('insufficient coverage')
        last = max((i for i, (_,v) in enumerate(after) if v != idle), default=-1)
        stable = after[last+1:]
        observed = None
        if active[-1] > idle and stable and retry-stable[0][0] >= 10**9:
            observed = (stable[0][0]-press)/1e6
        result.append(dict(pre_peak_delta_kib=max(active)-idle,
                           sampled_return_ms=observed, final_delta_kib=after[-1][1]-idle))
    return dict(baseline_kib=idle, max_gap_ms=max(gaps)/1e6, events=result)


if __name__ == '__main__':
    root = Path(sys.argv[1])
    print(json.dumps(analyze([json.loads(line) for line in (root/'timeline.jsonl').read_text().splitlines()],
                             json.loads((root/'cancel-observed.json').read_text())), indent=2))
