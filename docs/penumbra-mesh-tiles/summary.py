from pathlib import Path
import json,statistics
p=Path(__file__).parent
for name in ['results','hold']:
 arms=json.loads((p/(name+'.json')).read_text())['arms']
 for w in sorted(set(a['width'] for a in arms)):
  rows=[a for a in arms if a['width']==w]
  for mode in dict.fromkeys(a['mode'] for a in rows):
   subset=[a for a in rows if a['mode']==mode]
   assert len(subset)==2 and all(a['exact_files']==4 for a in subset)
   t=statistics.mean(v for a in subset for v in a['wall_ms'])
   h=statistics.mean(v[2] for a in subset for v in a['phase_ms'])
   if mode=='wide':base=t
   print(f'| {w} | {mode} | {t:.2f} | {h:.2f} |')
