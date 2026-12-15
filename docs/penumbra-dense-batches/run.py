import os,sys,time,json,subprocess,hashlib,signal,statistics
from pathlib import Path
root=Path(sys.argv[1]); width=int(sys.argv[2]); spp=int(sys.argv[3]); frames=int(sys.argv[4]); origin=sys.argv[5:8]; modes=sys.argv[8:]
pci=Path('/sys/bus/pci/devices/0000:03:00.0')
out=root/f"study-{width}-{spp}-{frames}";out.mkdir()
env={k:v for k,v in os.environ.items() if not k.startswith(("SOLIDCRAFT_EXPERIMENTAL_", "PENUMBRA_"))}
env.update(XDG_RUNTIME_DIR=f"/run/user/{os.getuid()}",XDG_CACHE_HOME=str(root/"cache"),VK_DRIVER_FILES="/usr/share/vulkan/icd.d/radeon_icd.json",MESA_VK_DEVICE_SELECT="1002:7550!",WGPU_BACKEND="vulkan",SOLIDCRAFT_GPU="hardware",SOLIDCRAFT_REQUIRE_GPU="1",PENUMBRA_BENCH_DIAGNOSTICS="1",SOLIDCRAFT_UPDATE_CHECK="0",SOLIDCRAFT_NO_TELEMETRY="1")
wrapper="import resource,sys,subprocess; r=subprocess.call(sys.argv[1:]); print('RSS_KIB,'+str(resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss),flush=True); sys.exit(r)"
results=[];ref=None
for i,mode in enumerate(modes):
 name=f"{i+1}-{mode}"
 e=env.copy()
 if mode not in ("base","threaded","batch2","batch4","threaded-batch2","threaded-batch4"):raise ValueError(mode)
 if mode.startswith("threaded"):e["SOLIDCRAFT_EXPERIMENTAL_THREADED_BVH"]="1"
 if "batch" in mode:e["SOLIDCRAFT_EXPERIMENTAL_SAMPLE_BATCH"]=mode[-1]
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
 rows=[]; phases=[]
 for l in logtext.splitlines():
  if l.startswith("OPUS_FRAME,"):
   a=l.split(",")
   rows.append(dict(frame=int(a[1]),triangles=int(a[2]),prepare_submission_ms=float(a[3]),submit_to_complete_ms=float(a[4]),wall_ms=float(a[5])))
  if l.startswith("PERF_TILED,"):
   a=l.split(",")[1:]
   phases.append(dict(zip(("tiled_prepare_ms","trace_wait_ms","readback_merge_ms","encoding_ms","max_wait_ms"),map(float,a[:5]))) | {"batches":list(map(int,a[5:]))})
  if l.startswith("RSS_KIB,"):rss=int(l.split(",")[1])
 assert len(rows)==len(phases)==frames,(len(rows),len(phases),frames)
 for row,phase in zip(rows,phases):
  row.update(phase)
  batch=int(mode[-1]) if "batch" in mode else 1
  counts=phase["batches"]
  assert len(counts)==4 and sum((i+1)*n for i,n in enumerate(counts))>0,counts
  assert counts[batch-1]>0 and not any(counts[batch:]),(mode,counts)
  if spp%batch==0:assert sum(counts)==counts[batch-1],(mode,counts)

 hashes={f.name:hashlib.sha256(f.read_bytes()).hexdigest() for f in dest.iterdir() if f.suffix in (".png",".exr")}
 assert len(hashes)==frames*2
 if ref is None:ref=hashes
 exact=hashes==ref
 r=dict(mode=mode,arm=i+1,width=width,height=width*9//16,samples=spp,frames=rows,exact_files=sum(hashes.get(k)==v for k,v in ref.items()),parallel_builds=logtext.count("PERF_ROUTE,parallel_build"),threaded_conversions=logtext.count("PERF_ROUTE,threaded_bvh"),rss_kib=rss,vram_peak_bytes=max(vram),process_s=time.perf_counter()-start)
 results.append(r);(out/"results.json").write_text(json.dumps(results,indent=2))
 print(r,flush=True)
 if not exact:raise RuntimeError("parity failed")
 if r["threaded_conversions"] != (frames if mode.startswith("threaded") else 0):raise RuntimeError("threaded route not verified")
print("ALL PASS",len(results),flush=True)
