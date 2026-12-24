"""Pair Vulkan allocation events and buffer lifetimes in an isolated capture."""
from dataclasses import dataclass
import json
from pathlib import Path
import sys


@dataclass
class Lifetime:
    start: int
    size: int
    end: int | None = None

    def live(self, stamp):
        return self.start <= stamp and (self.end is None or stamp < self.end)


def parse(lines):
    live = {}
    objects = {'sc_mem': [], 'sc_buf': []}
    for line in lines:
        if not line.startswith(('sc_mem ', 'sc_buf ')):
            continue
        kind, *fields = line.split()
        if len(fields) != (7 if kind == 'sc_mem' else 5):
            raise ValueError('malformed trace')
        stamp, device, event, handle, size = map(int, fields[:5])
        key = kind, device, handle
        if event == 0:
            if key in live or size <= 0:
                raise ValueError('duplicate or empty allocation')
            live[key] = Lifetime(stamp, size)
            objects[kind].append(live[key])
        elif event == 1:
            if key not in live or stamp < live[key].start:
                raise ValueError('unpaired release')
            live.pop(key).end = stamp
        else:
            raise ValueError('unsupported event: import, unimport or allocation failure')
    if not all(objects.values()):
        raise ValueError('missing buffer or device memory trace')
    return objects


def summarize(objects, events):
    result = []
    previous = 0
    for event in events:
        start, press, retry = (event[k] for k in ('before_ns', 'press_ns', 'retry_press_ns'))
        if event['phase'] != 'running' or not previous <= start < press < retry:
            raise ValueError('invalid cancellation interval')
        previous = retry
        row = {}
        for kind, spans in objects.items():
            active = [s for s in spans if s.live(press)]
            new = [s for s in active if s.start >= start]
            released = [s for s in new if not s.live(retry-1)]
            window = [s for s in spans if start <= s.start < retry]
            row[kind] = dict(
                at_press_bytes=sum(s.size for s in active),
                at_retry_bytes=sum(s.size for s in spans if s.live(retry-1)),
                created_in_window=len(window),
                created_after_press=sum(s.start >= press for s in window),
                window_survivors=sum(s.live(retry-1) for s in window),
                last_window_release_ms=max(((s.end-press)/1e6 for s in window
                                            if s.end is not None and press <= s.end < retry),
                                           default=None),
                new_live_at_press=len(new),
                new_live_bytes=sum(s.size for s in new),
                new_released=len(released),
                remaining_bytes=sum(s.size for s in new if s.live(retry-1)),
                last_release_ms=max(((s.end-press)/1e6 for s in released), default=None))
        result.append(row)
    if not result:
        raise ValueError('empty capture')
    return result


if __name__ == '__main__':
    root = Path(sys.argv[1])
    with (root/'solidcraft.log').open(errors='replace') as log:
        trace = parse(log)
    print(json.dumps(summarize(trace, json.loads((root/'cancel-observed.json').read_text())), indent=2))
