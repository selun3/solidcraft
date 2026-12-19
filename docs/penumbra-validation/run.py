#!/usr/bin/env python3
"""Explicit, fail-closed native Penumbra validation on an existing checkout.

Default is a dry run. No branch, worktree, installation or queue is changed.
Execution requires Dot's supplied clean revision, target directory and locks.
Receipts and image files are local-only; publish reviewed aggregate results.
"""
import argparse
import contextlib
import fcntl
import hashlib
import itertools
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
FLAGS = (
    "SOLIDCRAFT_EXPERIMENTAL_PARALLEL_PREPARATION",
    "SOLIDCRAFT_EXPERIMENTAL_PIPELINE_RESIDENCY",
    "SOLIDCRAFT_EXPERIMENTAL_SAMPLE_BATCH",
    "SOLIDCRAFT_EXPERIMENTAL_SCANLINE_ATLAS",
    "SOLIDCRAFT_EXPERIMENTAL_THREADED_BVH",
    "SOLIDCRAFT_EXPERIMENTAL_SCANLINE_GEOMETRY",
    "SOLIDCRAFT_EXPERIMENTAL_SCANLINE_LAYOUT",
)
BASE = (0, 0, 1, 0, 0, 0, 0)
ALL4 = (1, 1, 4, 1, 0, 0, 0)
THREADED = (0, 0, 1, 0, 1, 0, 0)
ALL5 = (1, 1, 4, 1, 1, 0, 0)
GEOMETRY = (0, 0, 1, 0, 0, 1, 0)
ALL6 = (1, 1, 4, 1, 1, 1, 0)
LAYOUT = (0, 0, 1, 0, 0, 0, 1)
ALL7 = (1, 1, 4, 1, 1, 1, 1)
IMAGE_EXTS = {".png", ".exr", ".rgba"}

def profile_name(p):
    return "p%d-c%d-b%d-a%d-t%d-g%d-l%d" % p

def configurations(stage):
    if stage in ("smoke", "stress"):
        return [ALL4]
    if stage == "matrix":
        return [(1,0,1,0,0,0,0),(0,1,1,0,0,0,0),(0,0,2,0,0,0,0),(0,0,4,0,0,0,0),(0,0,1,1,0,0,0),(1,1,2,1,0,0,0),ALL4]
    if stage == "threaded":
        return [THREADED,ALL5]
    if stage == "resident":
        return [GEOMETRY,ALL6]
    if stage == "layout":
        return [LAYOUT,ALL7]
    return [p for p in itertools.product((0,1),(0,1),(1,2,4),(0,1),(0,),(0,),(0,)) if p != BASE]

def cases(stage, backend):
    # (name, example, args after output dir, output expectation, env overrides)
    base = [
        ("sequence","penumbra_sequence_qualification",[],True,{}),
        ("tiled","penumbra_tiled_image_host",[],True,{}),
        ("narrow","penumbra_tiled_narrow",[],False,{}),
    ]
    if stage == "smoke":
        return base
    if stage == "factorial":
        return [("sequence-dense","penumbra_sequence_qualification",["dense"],True,{})]
    if stage in ("resident","layout"):
        return [base[0],("sequence-dense","penumbra_sequence_qualification",["dense"],True,{})]
    if stage in ("matrix","threaded"):
        base += [
            ("sequence-dense","penumbra_sequence_qualification",["dense"],True,{}),
            ("highres-small","penumbra_high_resolution",[],True,{}),
            ("aging","penumbra_aging",[],True,{}),
            ("contact","penumbra_crossing_contact",[],True,{}),
            ("absorption","penumbra_absorbing_contact",[],True,{}),
            ("finite-slab","penumbra_finite_slab",[],True,{}),
            ("glass","penumbra_glass_cad",[],True,{}),
            ("closed-mesh","penumbra_closed_mesh_cad",[],True,{}),
        ]
        if backend == "hardware":
            base += [("capacity","penumbra_tiled_scene_capacity",[],True,{}),
                     ("optical50","penumbra_tiled_optical_50",[],True,{})]
        return base
    if backend != "hardware":
        raise ValueError("stress stage requires hardware backend")
    return [
        ("uhd-host","penumbra_tiled_image_host",["uhd"],True,{}),
        ("uhd-2x","penumbra_high_resolution",["4k"],True,{}),
        ("8k-2x","penumbra_high_resolution",["8k"],True,{}),
        ("dense-4k","penumbra_tiled_scene_capacity",[],True,{"PENUMBRA_CAPACITY_4K":"1"}),
    ]

def hash_outputs(directory):
    result = {}
    for path in sorted(directory.rglob("*")):
        if path.is_file() and path.suffix.lower() in IMAGE_EXTS:
            with path.open("rb") as f:
                result[str(path.relative_to(directory))] = hashlib.file_digest(f,"sha256").hexdigest()
    return result

def write_json(path, obj):
    path.write_text(json.dumps(obj, indent=2, sort_keys=True)+"\n")

def git(*args):
    return subprocess.check_output(["git", "-C", str(ROOT), *args],text=True).strip()

def environment(backend, p, cache, target, overrides=None):
    env = os.environ.copy()
    # Do not inherit any of the experimental switches or capacity modes.
    for key in list(env):
        if key.startswith(("SOLIDCRAFT_EXPERIMENTAL_","SOLIDCRAFT_PRIVATE_","PENUMBRA_")):
            env.pop(key,None)
    for k in (*FLAGS,"PENUMBRA_CAPACITY_4K","PENUMBRA_CAPACITY_8K",
              "MESA_VK_DEVICE_SELECT","VK_ICD_FILENAMES","VK_DRIVER_FILES"):
        env.pop(k,None)
    for k,v in zip(FLAGS,p):
        if k == FLAGS[0] or (v != 0 and not (k == FLAGS[2] and v == 1)):
            env[k] = str(v)
    env.update(SOLIDCRAFT_GPU=backend, SOLIDCRAFT_REQUIRE_GPU="1",
               WGPU_BACKEND="vulkan", CARGO_TARGET_DIR=str(target),
               XDG_CACHE_HOME=str(cache), VK_DRIVER_FILES="/usr/share/vulkan/icd.d/"+("radeon_icd.json" if backend=="hardware" else "lvp_icd.json"))
    if backend=="hardware":
        env["MESA_VK_DEVICE_SELECT"]="1002:7550!"
    env.update(overrides or {})
    return env

def acquire_locks(stack):
    gate=Path.home()/".local/opt/solidcraft-integrated-test"
    paths=[gate/"build.lock",gate/"software-render.lock",
           Path.home()/".cache/solidcraft-radeon-validation.lock",
           Path("/run/user")/str(os.getuid())/"solidcraft-radeon-exclusive.lock",
           gate/"independent-compile.lock",
           Path.home()/".cache/solidcraft-independent-compile.lock"]
    for path in paths:
        f=stack.enter_context(path.open("rb"))
        try:
            fcntl.flock(f,fcntl.LOCK_EX|fcntl.LOCK_NB)
        except BlockingIOError as e:
            raise RuntimeError(f"shared lane busy: {path.name}") from e

def admit(backend, out):
    memory = Path("/proc/meminfo").read_text()
    available=int(next(line.split()[1] for line in memory.splitlines() if line.startswith("MemAvailable:")))
    if available < 40*1024*1024:
        raise RuntimeError("less than 40 GiB available RAM; defer")
    pressure = Path("/proc/pressure/memory")
    if pressure.is_file():
        full = next((line for line in pressure.read_text().splitlines() if line.startswith("full ")), None)
        if full is not None:
            avg10 = float(next(part.split("=")[1] for part in full.split() if part.startswith("avg10=")))
            if avg10 > 0.25:
                raise RuntimeError(f"memory full PSI avg10={avg10:.2f}%; defer")
    if shutil.disk_usage(out.parent).free < 30*(1<<30):
        raise RuntimeError("less than 30 GiB free disk; defer")
    if backend=="hardware":
        pci=Path("/sys/bus/pci/devices/0000:03:00.0")
        if (pci/"vendor").read_text().strip()!="0x1002" or (pci/"device").read_text().strip()!="0x7550":
            raise RuntimeError("expected Radeon adapter not found")
        for _ in range(3):
            if int((pci/"gpu_busy_percent").read_text())>8:
                raise RuntimeError("Radeon is busy; defer")
            time.sleep(.6)
        return pci
    return None

def run_command(command, env, log, timeout, pci=None):
    start=time.monotonic()
    vram_peak=None
    with log.open("w") as f:
        # Fresh wrapper gives the maximum RSS of its child (Linux KiB).
        # VRAM is device-wide, not job attribution. No GNU time dependency.
        measure = ("import resource,subprocess,sys; "
                   "rc=subprocess.call(sys.argv[1:]); "
                   "print('PENUMBRA_PEAK_CHILD_RSS_KIB='+str(resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss),flush=True); "
                   "sys.exit(rc if rc>=0 else 128-rc)")
        proc=subprocess.Popen([sys.executable,"-c",measure,*map(str,command)],cwd=ROOT,env=env,stdout=f,stderr=subprocess.STDOUT,start_new_session=True)
        try:
            while proc.poll() is None:
                if time.monotonic()-start > timeout:
                    raise TimeoutError("qualification command timed out")
                if pci is not None:
                    try:
                        value=int((pci/"mem_info_vram_used").read_text())
                        vram_peak=value if vram_peak is None else max(vram_peak,value)
                    except OSError:
                        pass
                time.sleep(.25)
        except BaseException:
            if proc.poll() is None:
                os.killpg(proc.pid,signal.SIGTERM)
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    os.killpg(proc.pid,signal.SIGKILL)
                    proc.wait()
            raise
    with log.open() as f:
        rss=[int(line.split("=",1)[1]) for line in f if line.startswith("PENUMBRA_PEAK_CHILD_RSS_KIB=")]
    receipt={"command":list(map(str,command)),"exit":proc.returncode,"wall_s":time.monotonic()-start,"device_vram_peak_bytes":vram_peak,
             "peak_child_rss_kib":rss[-1] if rss else None}
    if proc.returncode==0 and not rss:
        raise RuntimeError("resource wrapper produced no RSS receipt")
    write_json(log.with_suffix(".json"),receipt)
    if proc.returncode:
        raise RuntimeError(f"command failed ({proc.returncode}); see {log.name}")
    return receipt

def build_args(examples):
    return ["cargo","build","--locked","--offline","--profile","ci","-p","solidcraft-gpu",*itertools.chain.from_iterable(("--example",e) for e in examples)]

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stage",choices=("smoke","matrix","factorial","stress","threaded","resident","layout"),default="smoke")
    parser.add_argument("--backend",choices=("hardware","software"),default="hardware")
    parser.add_argument("--execute",action="store_true",help="explicit admission; default is dry run")
    parser.add_argument("--expected-head")
    parser.add_argument("--target-dir",type=Path)
    parser.add_argument("--out",type=Path)
    parser.add_argument("--timeout",type=int,default=1800,help="per-command timeout in seconds")
    parser.add_argument("--cache-mode",choices=("shared","fresh"),default="shared")
    a=parser.parse_args()
    selected=cases(a.stage,a.backend)
    modes=configurations(a.stage)
    plan={"stage":a.stage,"backend":a.backend,"cases":[{"name":c[0],"example":c[1],"args":c[2],"output":c[3],"extra_env":c[4]} for c in selected],
          "reference":profile_name(BASE),"candidates":[profile_name(p) for p in modes],
          "order":"A/B/B/A, new process per arm","driver_cache":a.cache_mode,
          "native_example_runs":len(selected)*len(modes)*4}
    if not a.execute:
        print(json.dumps(plan,indent=2));return
    if not all((a.expected_head,a.target_dir,a.out)) or a.timeout<=0:
        parser.error("--execute requires --expected-head, --target-dir, --out and positive --timeout")
    if git("rev-parse","HEAD")!=a.expected_head or git("status","--porcelain"):
        raise RuntimeError("checkout does not match expected clean HEAD")
    target=a.target_dir.resolve()
    out=a.out.resolve()
    if not target.is_dir() or out.exists() or not out.parent.is_dir():
        raise RuntimeError("use Dot's existing target and a new output directory")
    if out.is_relative_to(ROOT) or target.is_relative_to(out):
        raise RuntimeError("receipt directory must be outside source checkout and separate from target")
    with contextlib.ExitStack() as stack:
        acquire_locks(stack)
        pci=admit(a.backend,out)
        out.mkdir(mode=0o700)
        write_json(out/"plan.json",{**plan,"head":a.expected_head,
                   "rustc":subprocess.check_output(["rustc","--version"],text=True).strip(),
                   "started_utc":time.strftime("%Y-%m-%dT%H:%M:%SZ",time.gmtime())})
        cache=out/"driver-cache";cache.mkdir()
        env=environment(a.backend,BASE,cache,target)
        run_command(["python3","docs/penumbra-parallel-preparation/qualify.py"],env,out/"isolated-cpu.log",a.timeout)
        run_command(["cargo","test","--locked","--offline","--profile","ci","-p","solidcraft-gpu","--lib","wavefront::","--","--test-threads=1"],env,out/"crate-tests.log",a.timeout,pci)
        run_command(build_args(sorted(set(c[1] for c in selected))),env,out/"build.log",a.timeout)
        results=[]
        for name,example,extra,expects,overrides in selected:
            exe=target/"ci"/"examples"/example
            if not exe.is_file():
                raise RuntimeError(f"missing built example {example}")
            for candidate in modes:
                comparison=out/name/profile_name(candidate);comparison.mkdir(parents=True)
                pair_cache=comparison/"cache";pair_cache.mkdir()
                expected=None
                for index,p in enumerate((BASE,candidate,candidate,BASE)):
                    arm=comparison/f"{index}-{profile_name(p)}"
                    args=[exe,arm,*extra] if expects else [exe,*extra]
                    if not expects: arm.mkdir()
                    if shutil.disk_usage(out).free < 15*(1<<30):
                        raise RuntimeError("less than 15 GiB disk remaining; stop before next arm")
                    arm_cache=pair_cache
                    if a.cache_mode=="fresh":
                        arm_cache=comparison/f"cache-{index}"
                        arm_cache.mkdir()
                    receipt=run_command(args,environment(a.backend,p,arm_cache,target,overrides),comparison/f"{index}.log",a.timeout,pci)
                    hashes=hash_outputs(arm)
                    if expects and not hashes:
                        raise RuntimeError("native case returned no image/rgba evidence")
                    write_json(comparison/f"{index}-hashes.json",hashes)
                    if expected is None: expected=hashes
                    elif hashes!=expected:
                        raise RuntimeError(f"byte parity failed: {name} {profile_name(candidate)} arm {index}")
                    results.append({"case":name,"profile":profile_name(candidate),"arm":index,"mode":profile_name(p),
                                    "wall_s":receipt["wall_s"],"device_vram_peak_bytes":receipt["device_vram_peak_bytes"],
                                    "peak_child_rss_kib":receipt["peak_child_rss_kib"],
                                    "exact_file_parity":bool(expects)})
                    write_json(out/"results.json",results)
        if git("rev-parse","HEAD")!=a.expected_head or git("status","--porcelain"):
            raise RuntimeError("checkout changed during qualification")
        write_json(out/"completed.json",{"head":a.expected_head,"runs":len(results),"status":"executed checks passed; manual gates and CI still separate"})
        print(f"Completed {len(results)} native example runs; local receipts only.")
if __name__=="__main__":
    try: main()
    except (RuntimeError,ValueError,OSError,TimeoutError,subprocess.CalledProcessError) as e:
        print(f"NOT QUALIFIED: {e}",file=sys.stderr)
        sys.exit(1)
