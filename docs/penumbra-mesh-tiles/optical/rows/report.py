import json,statistics
rows=json.load(open('rows.json'))+json.load(open('high.json'))
assert len(rows)==52
for w,n in [(1920,4),(1920,64),(3840,32),(3840,64),(7680,4)]:
 for case in ['glass','opaque']:
  sub=[r for r in rows if (r['width'],r['spp'],r['case'])==(w,n,case)]
  modes=['base','large','parallel']
  def mean(m,k='frame_ms'):
   z=[r[k] for r in sub if r['mode']==m]
   assert len(z) in (0,2)
   return statistics.mean(z) if z else None
  b,l,t=[mean(m) for m in modes]
  fmt=lambda v:f'{v:.2f}' if v else '—'
  print(f'| {case} | {w} | {n} | {fmt(b)} | {fmt(l)} | {fmt(t)} | {100*(1-t/(b or l)):.2f}% | {fmt(mean("large","encode_ms"))} | {fmt(mean("parallel","encode_ms"))} |')
