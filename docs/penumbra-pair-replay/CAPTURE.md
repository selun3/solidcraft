# Replay of retained mesh hits from Penumbra Final

The diagnostic patch targets cf4ff83e4a091eead0d1c25667d385a70f153710.
Apply it only to a disposable checkout of that revision. It changes memory
requirements and performs synchronous disk writes. Never install that binary.
The queue code and scripts live in this directory on the research branch.

## Reproduction

Build the patched CLI and render one small trusted Final document per process.
Use a fresh private directory for PAIR_CAPTURE and an available, reserved GPU.
The diagnostic assumes a single geometry allocation, synchronous snapshots,
no adaptive mode and the ordinary mesh traversal. Keep films below one million
pixels and check the adapter storage limits. The film needs 128 bytes per slot
and the additional snapshot readback needs 96 bytes per slot. The diagnostic
writes raw geometry and rays locally. Treat them as private scene data.

    git apply --check "$RESEARCH/capture.patch"
    git apply "$RESEARCH/capture.patch"
    cargo build --locked --profile ci -p solidcraft-cli --bin solidcraft-cli
    mkdir "$OUT"
    PAIR_CAPTURE="$OUT" "$CLI" render "$DOC" --setup 'Optics | Penumbra' --out "$OUT/final.png" --timeout 150
    cmp "$OUT/final.png" "$UNPATCHED_PNG"

The measured glass, frost and SSS gallery documents used a 640×400 film,
16 spp, seed 2026 and yaw 0. Check the actual snapshot layout. These runs
produced two progressive previews followed by four completed tiles at 16 spp.
For those runs only, concatenate the four final tiles in submission order.

    cat "$OUT"/pairs-*-16.bin > "$OUT/full.bin"
    test "$(wc -c < "$OUT/full.bin")" -eq 24576000
    python -B "$RESEARCH/capture.py" "$OUT/geometry.bin" "$OUT/full.bin" "$OUT/check"
    for batch in "$OUT"/check/batch-*; do
        (cd "$batch" && PAIR_REPLAY_CAPTURE=1 "$QUEUE_BINARY" radeon)
    done

Use the queue.rs executable built as for the synthetic queue test. Repeat with
the software adapter and the matching Vulkan ICD. The capture flag disables
synthetic resampling. Each batch contains up to 73,728 records in tile and
pixel order, excluding empty slots. This is not GPU scheduling order.

## Scope of the checks

Each intersect invocation can overwrite its own slot. Only the last observed
same-shell comparison per pixel survives across bounces and samples. Shadow
rays and subsequent recovery calls are excluded. This is a local decision,
not necessarily the final visible surface. The auditor rejects duplicate
coordinates, inconsistent owner, source plane, orientation and tie decisions.
It handles unparented shells. Two integer predicates independently reconstruct
the geometric order with the compensated origin. The exact geometric result
alone cannot authorize a change to the material or medium.

All three patched PNGs matched the unmodified installed CLI byte for byte.
All 297,669 recorded choices agreed with both predicates. Of these, 1,233
used nonzero origin lows. All were exterior contests. No ambiguous ownership
ties were observed. Interior hits, nested media and grazing conflicts need
additional fixtures before any production decision.

## Queue cost

The CSV retains the warmup AB and measured ABBA then BAAB per run.
Medians below are host microseconds across 16 observations per arm on RADV
RX 9070 XT, four runs. A resolves inline, B uses an indirect queue.
A separate llvmpipe run verified the same orders and deferred counts.
Both paths include submission and readback. This excludes capture, scene
preparation and rendering, so these numbers cannot predict whole-frame time.

| Scene | Pairs | Deferred | A | B |
|---|---:|---:|---:|---:|
| Glass | 73728 | 109 | 1667 | 1699 |
| Glass | 36381 | 33 | 1649.5 | 1701 |
| Frost | 73728 | 107 | 1678.5 | 1715 |
| Frost | 36358 | 33 | 1656.5 | 1676.5 |
| SSS | 73728 | 31 | 900 | 1549 |
| SSS | 3746 | 0 | 138 | 147.5 |

Keep the inline control for these inputs. The earlier synthetic sparse
speedup did not carry over to any of these recorded batches.
