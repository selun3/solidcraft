#!/usr/bin/env python3
"""Four-arm exact scanline benchmark, on a pinned native binary.

Invoke only with the shared build/render/Radeon locks held. The caller
must verify the source SHA and use a clean, newly built binary.
No application install or private input. Each output directory is new.
"""
import argparse
import csv
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time

MODES = {"base": (0,0), "cache": (1,0), "parallel": (0,1), "both": (1,1)}
# Two counterbalanced orders for each short sequence, with driver disk
# cache warmed by a separate unmeasured reference process.
ORDERS = [("base","cache","both","parallel"),("parallel","both","cache","base")]
PCI = Path("/sys/bus/pci/devices/0000:03:00.0")

def env_for(mode, cache):
    env = {k:v for k,v in os.environ.items() if not k.startswith(("SOLIDCRAFT_EXPERIMENTAL_", "SOLIDCRAFT_PRIVATE_", "PENUMBRA_"))}
    env.pop("VK_ICD_FILENAMES",None)
    env.update(SOLIDCRAFT_GPU="hardware",SOLIDCRAFT_REQUIRE_GPU="1",
               VK_DRIVER_FILES="/usr/share/vulkan/icd.d/radeon_icd.json",
               MESA_VK_DEVICE_SELECT="1002:7550!",WGPU_BACKEND="vulkan",
               XDG_CACHE_HOME=str(cache),PENUMBRA_BENCH_DIAGNOSTICS="1")
    for flag,on in zip(("SOLIDCRAFT_EXPERIMENTAL_SCANLINE_LAYOUT","SOLIDCRAFT_EXPERIMENTAL_PARALLEL_PREPARATION"),MODES[mode]):
        if on: env[flag]="1"
    return env

def hashes(out):
    return {f.name:hashlib.sha256(f.read_bytes()).hexdigest() for f in sorted(out.iterdir()) if f.suffix in (".exr",".png")}

def run(binary,out,kind,mode,cache,frames,width,samples):
    log=out.with_suffix(".log")
    # Wait/measure child in a new interpreter for per-process peak RSS.
    wrapper="import resource,sys,subprocess; r=subprocess.call(sys.argv[1:]); print('RSS_KIB,'+str(resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss),flush=True); sys.exit(r)"
    started=time.perf_counter()
    vram=[]
    with log.open("w") as f:
        p=subprocess.Popen([sys.executable,"-c",wrapper,str(binary),str(out),kind,str(frames),str(width),str(samples)],env=env_for(mode,cache),stdout=f,stderr=subprocess.STDOUT,start_new_session=True)
        try:
            while p.poll() is None:
                if time.perf_counter()-started>180: raise TimeoutError("native sequence timeout")
                vram.append(int((PCI/"mem_info_vram_used").read_text()))
                time.sleep(.02)
        except BaseException:
            import signal
            os.killpg(p.pid,signal.SIGTERM)
            try:p.wait(timeout=5)
            except subprocess.TimeoutExpired:os.killpg(p.pid,signal.SIGKILL);p.wait()
            raise
    wall=time.perf_counter()-started
    text=log.read_text()
    if p.returncode:raise RuntimeError(f"{kind} {mode} exited {p.returncode}: {text[-4000:]}")
    phases=[];result=[];routes=[]
    for line in text.splitlines():
        if line.startswith("PERF_ROUTE,"): routes.append(line.split(",")[1])
        elif line.startswith("PERF_PHASE,"):phases.append([float(x) for x in line.split(",")[1:]])
        elif line.startswith("PERF_FRAME,"):
            f=line.split(",")[1:]
            result.append(dict(frame=int(f[0]),pose=float(f[1]),capture_ms=float(f[2]),png_ms=float(f[3]),wall_ms=float(f[4]),
                         builds=int(f[5]),hits=int(f[6]),refits=int(f[7]),bypasses=int(f[8]),retained_bytes=int(f[9]),device_opens=int(f[10]),
                         parallel_builds=routes.count("parallel_build"),parallel_indexed=routes.count("parallel_indexed")))
            routes=[]
        elif line.startswith("RSS_KIB,"):rss=int(line.split(",")[1])
    assert len(result)==len(phases)==frames,(len(result),len(phases),frames)
    for r,phase in zip(result,phases):
        r.update(dict(zip(("open_ms","preparation_ms","trace_wait_ms","readback_merge_ms","sink_ms","render_ms"),phase)))
    h=hashes(out);assert len(h)==2*frames
    return {"frames":result,"hashes":h,"process_s":wall,"rss_kib":rss,"vram_peak_bytes":max(vram) if vram else None}

def main():
    a=argparse.ArgumentParser(description=__doc__)
    a.add_argument("binary",type=Path);a.add_argument("output",type=Path)
    a.add_argument("--fixtures",nargs="+",choices=("motion","repeat","glass"),default=["motion","repeat"])
    a.add_argument("--frames",type=int,default=8);a.add_argument("--width",type=int,default=128);a.add_argument("--samples",type=int,default=8)
    a.add_argument("--cycles",type=int,choices=(1,2),default=2)
    a.add_argument("--modes",nargs="+",choices=tuple(MODES),default=list(MODES))
    a.add_argument("--encode",action="store_true",help="also encode and compare decoded H.264 frames (not the Animation exporter)")
    a.add_argument("--source",required=True);a.add_argument("--implementation",required=True)
    opt=a.parse_args()
    if "base" not in opt.modes: a.error("base must be included")
    orders=[tuple(mode for mode in order if mode in opt.modes) for order in ORDERS[:opt.cycles]]
    root=opt.output;root.mkdir(mode=0o700)
    assert (PCI/"vendor").read_text().strip()=="0x1002" and (PCI/"device").read_text().strip()=="0x7550"
    cache=root/"driver-cache";cache.mkdir()
    meta={"source":opt.source,"implementation":opt.implementation,"binary_sha256":hashlib.sha256(opt.binary.read_bytes()).hexdigest(),
          "frames":opt.frames,"width":opt.width,"samples":opt.samples,"cycles":opt.cycles,"orders":orders,"fixtures":opt.fixtures,"encode":opt.encode}
    (root/"manifest.json").write_text(json.dumps(meta,indent=2))
    results=[]
    for kind in opt.fixtures:
        print("warmup",kind,flush=True)
        warm=run(opt.binary,root/f"{kind}-warmup",kind,"base",cache,opt.frames,opt.width,opt.samples)
        (root/f"{kind}-cold.json").write_text(json.dumps(warm,indent=2))
        reference=warm["hashes"]
        decoded_ref=None
        for cycle,order in enumerate(orders,1):
            for mode in order:
                print(kind,cycle,mode,flush=True)
                name=f"{kind}-{cycle}-{mode}"
                r=run(opt.binary,root/name,kind,mode,cache,opt.frames,opt.width,opt.samples)
                if reference!=r["hashes"]:
                    (root/f"{name}-mismatch.json").write_text(json.dumps({"reference":reference,"candidate":r},indent=2))
                    raise RuntimeError(f"file parity failed {name}")
                if opt.encode:
                    begin=time.perf_counter()
                    video=root/f"{name}.mp4"
                    subprocess.run(["ffmpeg","-v","error","-nostdin","-framerate","24","-i",str(root/name/"frame-%04d.png"),
                                    "-c:v","libx264","-preset","fast","-crf","18","-threads","1","-pix_fmt","yuv420p","-map_metadata","-1",str(video)],check=True)
                    r["encode_s"]=time.perf_counter()-begin
                    r["render_process_plus_encode_s"]=r["process_s"]+r["encode_s"]
                    decoded=subprocess.check_output(["ffmpeg","-v","error","-nostdin","-i",str(video),"-f","framemd5","-"])
                    count=sum(1 for line in decoded.splitlines() if line and not line.startswith(b"#"))
                    assert count==opt.frames,(count,opt.frames)
                    if decoded_ref is None:decoded_ref=decoded
                    elif decoded_ref!=decoded:raise RuntimeError("decoded video mismatch")
                    r["decoded_exact_frames"]=count
                    r["mp4_sha256"]=hashlib.sha256(video.read_bytes()).hexdigest()
                    (root/f"{name}.framemd5").write_bytes(decoded)
                r.update(kind=kind,cycle=cycle,mode=mode,exact_files=len(reference))
                results.append(r)
                (root/"results.json").write_text(json.dumps(results,indent=2))
                print(f"PASS {name}: {len(reference)} exact files; last stats {r['frames'][-1]}",flush=True)
    with (root/"frames.csv").open("w") as f:
        rows=[dict(kind=r["kind"],cycle=r["cycle"],mode=r["mode"],**x) for r in results for x in r["frames"]]
        w=csv.DictWriter(f,fieldnames=list(rows[0]),lineterminator="\n");w.writeheader();w.writerows(rows)
    with (root/"processes.csv").open("w") as f:
        fields=["kind","cycle","mode","process_s","rss_kib","vram_peak_bytes","exact_files","encode_s","render_process_plus_encode_s","decoded_exact_frames","mp4_sha256"]
        w=csv.DictWriter(f,fieldnames=fields,extrasaction="ignore",lineterminator="\n");w.writeheader();w.writerows(results)
    print("ALL PASS",len(results),flush=True)
if __name__=="__main__":main()
