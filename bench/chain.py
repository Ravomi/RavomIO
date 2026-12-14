"""Read Cargo 1.100 --timings HTML without executing embedded JavaScript."""
import json
import sys
from pathlib import Path

html = Path(sys.argv[1]).read_text()
units, _ = json.JSONDecoder().raw_decode(html.split('const UNIT_DATA = ', 1)[1])
if not units:
    sys.exit('No compiled units; try a fresh target directory')
by_id = {u['i']: u for u in units}
parents = {}
events = []
for u in units:
    start = u['start']
    end = start + u['duration']
    if end > start:
        events.extend([(start, 1), (end, -1)])
    for key in ('unblocked_units', 'unblocked_rmeta_units'):
        for child in u[key]:
            if child in by_id:
                parents.setdefault(child, []).append(u['i'])
active = peak = 0
for _, delta in sorted(events):
    active += delta
    peak = max(active, peak)


def finish(unit):
    return unit['start'] + unit['duration']


last = max(units, key=finish)
span = finish(last) - min(u['start'] for u in units)
work = sum(u['duration'] for u in units)
print(f'{len(units)} units, span {span:.2f}s, average {work/max(span, .001):.2f}, peak {peak}')
# Observed unlocks only, not a full dependency graph. Metadata can unlock
# downstream work before codegen ends, so durations must not be summed.
chain = []
seen = set()
while last['i'] not in seen:
    seen.add(last['i'])
    chain.append(last)
    candidates = parents.get(last['i'], [])
    if not candidates:
        break
    last = max((by_id[i] for i in candidates), key=lambda p: min(finish(p), last['start']))
for u in reversed(chain):
    print(f"{u['start']:6.2f} .. {finish(u):6.2f}  {u['name']}{u['target']}")
