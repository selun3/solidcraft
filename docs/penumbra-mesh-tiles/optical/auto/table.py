import json,statistics
rows=json.load(open('auto.json'))
assert len(rows)==24
for k,w in [('opus',3840),('station',3840),('opus',7680)]:
 a=[r for r in rows if r['scene']==k and r['width']==w and r['case']=='film']
 assert [r['mode'] for r in a]==['off','auto','auto','off']
 x,y=[statistics.mean(r['frame_ms'] for r in a if r['mode']==m) for m in ['off','auto']]
 print(f"| {k} | {w}×{w*9//16} | {a[0]['spp']} | {x:.2f} | {y:.2f} | {100*(1-y/x):.2f}% | {a[0]['calls']} → {a[1]['calls']} |")
