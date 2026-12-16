import os,sys,time,json,subprocess,hashlib,signal,math
from pathlib import Path
root=Path(sys.argv[1]); width=int(sys.argv[2]); spp=int(sys.argv[3]); frames=int(sys.argv[4]); origin=sys.argv[5:8]; modes=sys.argv[8:]
assert width>0 and width%16==0 and spp>0 and frames>0 and modes and modes[0] in ("base","threaded")
assert all(m.removesuffix("-occupancy").removesuffix("-profile") in ("base","threaded","threaded-batch2","threaded-batch4","threaded-sparse","threaded-opaque","threaded-unroll","threaded-opaque-unroll") for m in modes)
pci=Path('/sys/bus/pci/devices/0000:03:00.0')
out=root/f"timestamp-{width}-{spp}-{frames}";out.mkdir()
(out/"manifest.json").write_text(json.dumps({"width":width,"height":width*9//16,"samples":spp,"frames":frames,"modes":modes,"binary_sha256":hashlib.sha256((root/"render").read_bytes()).hexdigest()},indent=2)+"\n")
env={k:v for k,v in os.environ.items() if not k.startswith(("SOLIDCRAFT_EXPERIMENTAL_", "PENUMBRA_"))}
# Pin the historical baseline even when production defaults advance.
for feature in ("THREADED_BVH","OPAQUE_TRACE","UNROLLED_SLABS","LARGE_TILES","DISPLAY_ROWS"):
 env["SOLIDCRAFT_EXPERIMENTAL_"+feature]="0"
env.update(XDG_RUNTIME_DIR=f"/run/user/{os.getuid()}",XDG_CACHE_HOME=str(root/"cache"),VK_DRIVER_FILES="/usr/share/vulkan/icd.d/radeon_icd.json",MESA_VK_DEVICE_SELECT="1002:7550!",WGPU_BACKEND="vulkan",SOLIDCRAFT_GPU="hardware",SOLIDCRAFT_REQUIRE_GPU="1",PENUMBRA_BENCH_DIAGNOSTICS="1",SOLIDCRAFT_UPDATE_CHECK="0",SOLIDCRAFT_NO_TELEMETRY="1")
wrapper="import resource,sys,subprocess; r=subprocess.call(sys.argv[1:]); print('RSS_KIB,'+str(resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss),flush=True); sys.exit(r)"
results=[];ref=None;queue_ref=None
for i,mode in enumerate(modes):
 name=f"{i+1}-{mode}"
 e=env.copy()
 occupancy=mode.endswith("-occupancy")
 profiled=occupancy or mode.endswith("-profile")
 route=mode.removesuffix("-occupancy").removesuffix("-profile")
 if route not in ("base","threaded","threaded-batch2","threaded-batch4","threaded-sparse","threaded-opaque","threaded-unroll","threaded-opaque-unroll"):raise ValueError(mode)
 if route.startswith("threaded"):e["SOLIDCRAFT_EXPERIMENTAL_THREADED_BVH"]="1"
 if "opaque" in route:e["SOLIDCRAFT_EXPERIMENTAL_OPAQUE_TRACE"]="1"
 if "unroll" in route:e["SOLIDCRAFT_EXPERIMENTAL_UNROLLED_SLABS"]="1"
 if "batch" in route:e["SOLIDCRAFT_EXPERIMENTAL_SAMPLE_BATCH"]=route[-1]
 if profiled:e["SOLIDCRAFT_EXPERIMENTAL_GPU_TIMESTAMPS"]="1"
 if occupancy:e["SOLIDCRAFT_EXPERIMENTAL_GPU_OCCUPANCY"]="1"
 sparse=route=="threaded-sparse"
 if sparse:
  assert not occupancy,"sparse schedule requires a different launched-lane denominator"
  e["SOLIDCRAFT_EXPERIMENTAL_SPARSE_TAIL"]="1"
 print("START",name,flush=True)
 start=time.perf_counter();vram=[];log=out/f"{name}.log";dest=out/name
 with log.open("w") as f:
  p=subprocess.Popen([sys.executable,"-c",wrapper,str(root/"render"),str(root/"geometry.bin"),str(dest),str(width),str(spp),str(frames),"filtered",*origin],env=e,stdout=f,stderr=subprocess.STDOUT,start_new_session=True)
  try:
   while p.poll() is None:
    if time.perf_counter()-start>300:raise TimeoutError(name)
    vram.append(int((pci/"mem_info_vram_used").read_text()));time.sleep(.03)
  except BaseException:
   os.killpg(p.pid,signal.SIGTERM)
   try:p.wait(timeout=5)
   except subprocess.TimeoutExpired:os.killpg(p.pid,signal.SIGKILL);p.wait()
   raise
 logtext=log.read_text()
 if p.returncode:raise RuntimeError(logtext[-2000:])
 rows=[]; phases=[]; gpu=[]; sparse_receipts=[]
 for l in logtext.splitlines():
  if l.startswith("OPUS_FRAME,"):
   a=l.split(",")
   rows.append(dict(frame=int(a[1]),triangles=int(a[2]),prepare_submission_ms=float(a[3]),submit_to_complete_ms=float(a[4]),wall_ms=float(a[5])))
  if l.startswith("PERF_TILED,"):
   a=l.split(",")[1:]
   phases.append(dict(zip(("tiled_prepare_ms","trace_wait_ms","readback_merge_ms","encoding_ms","max_wait_ms"),map(float,a[:5]))) | {"batches":list(map(int,a[5:]))})
  if l.startswith("PERF_GPU,"):
   a=l.split(",")[1:]
   assert len(a)==11,a
   gpu.append({"gpu_samples":int(a[0]),"gpu_batches":int(a[1]),**dict(zip(("gpu_primary_ms","gpu_intersect_ms","gpu_shade_ms","gpu_shadow_ms","gpu_sum_ms","gpu_span_ms","host_submit_map_ms","host_wait_ms","host_collect_ms"),map(float,a[2:])))})
  if l.startswith("PERF_GPU_BOUNCE,"):
   a=l.split(",")[1:]
   assert len(a)==4 and gpu,a
   bounces=gpu[-1].setdefault("gpu_bounces",[])
   assert int(a[0])==len(bounces),a
   bounces.append(dict(zip(("intersect_ms","shade_ms","shadow_ms"),map(float,a[1:]))))
  if l.startswith("PERF_GPU_QUEUE,"):
   a=list(map(int,l.split(",")[1:]))
   assert len(a)==4 and gpu,a
   queues=gpu[-1].setdefault("gpu_queues",[])
   assert a[0]==len(queues),a
   queues.append(dict(zip(("live","launched","empty_samples"),a[1:])))
  if l.startswith("PERF_SPARSE_TAIL,"):
   a=list(map(int,l.split(",")[1:]))
   assert len(a)==3
   sparse_receipts.append(a)
  if l.startswith("RSS_KIB,"):rss=int(l.split(",")[1])
 assert len(rows)==len(phases)==frames,(len(rows),len(phases),frames)
 for row,phase in zip(rows,phases):
  row.update(phase)
  batch=int(route[-1]) if "batch" in route else 1
  counts=phase["batches"]
  assert len(counts)==4 and sum((i+1)*n for i,n in enumerate(counts))>0,counts
  assert counts[batch-1]>0 and not any(counts[batch:]),(mode,counts)
  if spp%batch==0:assert sum(counts)==counts[batch-1],(mode,counts)

 assert len(sparse_receipts)==(frames if sparse else 0)
 for row,receipt in zip(rows,sparse_receipts):
  samples=sum((i+1)*v for i,v in enumerate(row["batches"]))
  assert receipt==[samples,samples*5,samples*10],receipt
  row["sparse_completed_samples"],row["sparse_prepare_passes"],row["sparse_dispatches"]=receipt
 assert len(gpu)==(frames if profiled else 0),(mode,len(gpu),frames)
 if profiled:
  for row,timing in zip(rows,gpu):
   assert timing["gpu_samples"]==sum((i+1)*v for i,v in enumerate(row["batches"]))
   assert timing["gpu_batches"]==sum(row["batches"])
   assert all(math.isfinite(v) and v>=0 for k,v in timing.items() if k not in ("gpu_bounces","gpu_queues"))
   bounces=timing["gpu_bounces"]
   assert len(bounces)==8
   assert all(math.isfinite(v) and v>=0 for b in bounces for v in b.values())
   for stage in ("intersect","shade","shadow"):
    assert abs(sum(b[stage+"_ms"] for b in bounces)-timing["gpu_"+stage+"_ms"])<0.001
   queues=timing.get("gpu_queues",[])
   assert len(queues)==(8 if occupancy else 0)
   if occupancy:
    assert queues[0]["live"]==width*(width*9//16)*spp,queues[0]
    for q in queues:
     assert 0<=q["live"]<=q["launched"] and 0<=q["empty_samples"]<=timing["gpu_samples"]
     assert q["launched"]==queues[0]["launched"]
    assert all(a["live"]>=b["live"] for a,b in zip(queues,queues[1:])),queues
   assert timing["gpu_span_ms"]>0
   row.update(timing)
 if occupancy:
  queues=[r["gpu_queues"] for r in rows]
  if queue_ref is None:queue_ref=queues
  else:assert queues==queue_ref,"active queue count mismatch"
 hashes={f.name:hashlib.sha256(f.read_bytes()).hexdigest() for f in dest.iterdir() if f.suffix in (".png",".exr")}
 assert len(hashes)==frames*2
 if ref is None:ref=hashes
 exact=hashes==ref
 r=dict(mode=mode,arm=i+1,width=width,height=width*9//16,samples=spp,frames=rows,exact_files=sum(hashes.get(k)==v for k,v in ref.items()),parallel_builds=logtext.count("PERF_ROUTE,parallel_build"),threaded_conversions=logtext.count("PERF_ROUTE,threaded_bvh"),rss_kib=rss,vram_peak_bytes=max(vram),process_s=time.perf_counter()-start)
 r["opaque_conversions"]=logtext.count("PERF_ROUTE,opaque_trace")
 r["unrolled_conversions"]=logtext.count("PERF_ROUTE,unrolled_slabs")
 results.append(r);(out/"results.json").write_text(json.dumps(results,indent=2))
 print(r,flush=True)
 if not exact:raise RuntimeError("parity failed")
 assert r["opaque_conversions"]==(frames if "opaque" in route else 0),r
 assert r["unrolled_conversions"]==(frames if "unroll" in route else 0),r
 if r["threaded_conversions"] != (frames if route.startswith("threaded") else 0):raise RuntimeError("threaded route not verified")
(out/"complete.json").write_text(json.dumps({"completed_arms":len(results),"exact_files":sum(r["exact_files"] for r in results)})+"\n")
print("ALL PASS",len(results),flush=True)
