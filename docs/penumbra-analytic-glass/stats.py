from pathlib import Path
import json,statistics
p=Path(__file__).parent
for name in ['results','large']:
 data=json.loads((p/(name+'.json')).read_text())
 for mode in ['reference','analytic','unroll','both']:
  a=[x for x in data['arms'] if x['width']>=512 and x['mode']==mode]
  wall=statistics.mean(w for x in a for w in x['wall_ms'])
  trace=statistics.mean(w[2] for x in a for w in x['phase_ms'])
  if mode=='reference':base=wall
  print(f"| {a[0]['width']} | {mode} | {wall:.2f} | {trace:.2f} | {100*(wall/base-1):+.2f}% |")
