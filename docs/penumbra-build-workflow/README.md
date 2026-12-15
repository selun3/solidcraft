# PR #15 build workflow and matched-cache edit benchmark

2026-12-15, Andromeda (32 logical CPUs, approximately 59 GiB RAM).
Shared index #17 and actual remote draft #15 HEAD were checked
before work. Exact tested source:
**cf13c6b2aaebf4ebbe73af0f7a0ada3abe6faa63**.
No new worktree or branch, no desktop build, GPU dispatch, global
Cargo config change, installation or merge. This is compilation
evidence, not a new native renderer correctness result.

## Isolation and policy

The previous target belonged to Dot's combined test-build lane.
After acquiring the shared build and independent-compile locks,
a Btrfs CoW reflink copy (1.504 s) seeded the **private PR15 target**
at `$HOME/.cache/solidcraft-performance-pr15/target-rust1.99.1`.
The original is never written by this front. No hard-linked shared
writable artifacts; no routine cargo clean. Keep Cargo's downloaded
registry cache and use locked, offline Rust/Cargo 1.99.1, profile ci.
Cargo revalidates the copied artifacts, and the first check and build
passed. The local owner record pins the worktree, toolchain, profiles
and Cargo config identity; incompatible compiler/linker/flag/profile
variants must have their own target.

Local entry point on Andromeda:
`$HOME/.cache/solidcraft-performance-pr15/perf-build`. It admits
only the GPU crate, uses its private target lock, and the common
heavy compile locks for build/test. Lightweight checks use 4 jobs
and the private lock; with low available memory or elevated memory
PSI they refuse to run. Heavy compilation starts with 16 jobs on
a free machine, reduces to 4 if other CPU load warrants it, and
requires the shared lane and resource admission. No GPU tests
through this CPU-only wrapper. The only admitted test filter is
the known CPU timestamp decoder suite; full native test compilation
is deliberately separate. Each invocation records HEAD, lock
waiting, build wall, sampled process-tree RSS/swap, system swap
page counters, sampled linker activity and Cargo timings.
No separate change to the shared workstream policy or Dot's lane.

## Matched real-edit benchmark

First lock acquisition waited 40.004 s, then failed memory PSI
admission before starting a compile. Repeated only after pressure
fell. Two measured pairs in opposite order: 4/16 then 16/4.
Same real source edit in `crates/gpu/src/wavefront/sparse_tail.rs`:
`RESERVE_BYTES: u64 = 64 * 1024` changed temporarily to
`65 * 1024`. This changes an actual admission constant, not a
timestamp-only touch. The edit was reverted exactly, including
the original mtime, after each arm. The source hash matched in
all four edited runs. Before each arm restore the same warm
baseline target snapshot at the same path via reflink; OS page
cache and background system activity are not reset. Build
`solidcraft-gpu --lib` only. No desktop or dev-dependency test build.

| Arm | Jobs | Wall (s) | Cargo unit (s) | Peak sampled tree RSS (MiB) | System swap-in pages | Swap-out pages |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Pair 1 A | 4 | 3.860 | 3.62 | 716.1 | 4906 | 0 |
| Pair 1 B | 16 | 3.090 | 2.72 | 832.6 | 812 | 0 |
| Pair 2 B | 16 | 2.832 | 2.49 | 863.4 | 103 | 0 |
| Pair 2 A | 4 | 3.861 | 3.60 | 709.7 | 48 | 0 |

Mean wall 3.8605 -> 2.9610 s (about **23.3% lower**). Each edited
arm reused 147 units and rebuilt only one (solidcraft-gpu).
Cargo timing reports confirm a single critical crate, and 250 ms
sampling observed one simultaneous rustc in every edited arm.
The measured difference favors 16 on this machine and cache, but
does not establish crate-level parallel scaling; rustc's own
internal parallelism and system state may contribute. Small sample
size and unreset OS cache limit generalization. All edited builds
exit 0; no sampled process-tree swap usage, no system swap-out,
some system-wide swap-in (not attributable solely to Cargo).

Queue wait on successful pairs was <0.001 s and 4.001 s;
total campaign wall including checks, snapshot/restore, and
waiting was 17.96 s and 14.98 s. Do not fold lock time or snapshot
overhead into the edited compilation comparison. These are rlib
builds: no external final executable linker observed. Link activity
sampled at 250 ms was 0 s, not a measurement of a desktop linker.
A separate executable witness link was not run because the heavy
lane became occupied by another workstream. No evidence yet to
justify changing linker or introducing sccache.

## Cache qualification and wrapper smoke

Initial exact-head targeted check: 2.818 s, 147 fresh / 2 rebuilt
(solidcraft-render 1.46 s and solidcraft-gpu 0.74 s).
Exact-head library build: 2.834 s, 147 fresh / 1 rebuilt.
Unedited warm repeats: 0.254–0.255 s, 148/148 units fresh.
Final restored checks confirmed the cache was stable and the
worktree clean, with no benchmark edit committed.

The coordinated identity guard initially refused the local
wrapper because the seed owner record lacked its new signature.
Recorded the measured exact-head toolchain/profile/config signature,
without disabling the guard or changing global configuration.
Wrapper check with another workstream's heavy compile locks
occupied: 4 jobs, exit 0, 0.255 s measured wall, 0.019 s
private lock wait, 13.2 MiB peak sampled RSS, no swap-in/out.
This is cache reuse, not an edited-build acceleration.

## Reproduction on Andromeda

From the exact #15 worktree, use the local private-target wrapper:

    $HOME/.cache/solidcraft-performance-pr15/perf-build check solidcraft-gpu
    $HOME/.cache/solidcraft-performance-pr15/perf-build build solidcraft-gpu

For the edit experiment, the local benchmark script requires the
expected clean SHA, checks resource admission under the shared locks,
takes a reflink snapshot after stable baseline and restores it
before each arm. Run the two counterbalanced pairs separately:

    PERF_BENCH_HEAD=$(git rev-parse HEAD) PERF_BENCH_ORDER=4,16 python3 "$HOME/.cache/solidcraft-performance-pr15/benchmark-edit.py"
    PERF_BENCH_HEAD=$(git rev-parse HEAD) PERF_BENCH_ORDER=16,4 python3 "$HOME/.cache/solidcraft-performance-pr15/benchmark-edit.py"

The underlying measured command (with the private target explicitly
set) is:

    cargo +1.99.1 build --lib -p solidcraft-gpu --offline --locked --profile ci -j 4 --timings --message-format json

Use -j 16 for the matched arm. Do not run these commands manually
against Dot's target, or while another heavyweight build owns the
locks. Keep raw local JSON logs and HTML timing reports in the
private benchmark directories. [Aggregate receipts](receipts.json)
retain the exact unit timing data, command, source digests and
resource samples. Reuse the private target across compatible source
revisions, check the changed crate first, and only build the exact
native candidate when needed.

This additionally compiles the previously unbuilt selective-tail
candidate as part of the exact-head library. No GPU execution,
native image parity, full crate test suite, desktop linking/CI or
new installation is qualified in this round. The installed combined
release remains 56c22b5. Dot remains the only integration-build owner.
