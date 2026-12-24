# Submission experiments on #83

These mutually exclusive patches are for measurement on a clean checkout.
Neither is enabled in the shipping renderer. Both retain the 2 KiB ordinal
table in A and B and preserve the existing batch boundaries. A submits once
per sample. B submits the entire batch in order. The submit patch records
one command buffer per sample, the single patch records one per batch.
Only the device-side ordinal copy is safe here; a shared queue write could
give several samples the same RNG state.

Apply one patch, build the CLI and run on an idle reserved GPU. Use a
17-pose hdr_motion.py output directory for each HDR. Keep the two HDR
inputs separate. Repeat with --group-batch 2 and a fresh output directory.

```sh
git apply docs/penumbra-optics/submissions/single.patch
cargo build --locked --profile ci -p solidcraft-cli --bin solidcraft-cli
python docs/penumbra-optics/ordinal_abba.py "$CLI" "$HDR_RUN" "$OUTPUT" --group-batch 4
```

On RX 9070 XT, each patch passed 168 CLI PNG comparisons to retained
controls (two HDR maps, two batch sizes, 16/64/256 spp, AB warmup then
three ABBA blocks). The route marker reports the first actual batch,
which may stop at the three-sample preview checkpoint. Timings are
end-to-end CLI milliseconds. Positive deltas mean slower. See the JSON
files for the individual measured samples and medians.

* Multiple buffers per submission ranged from −5.74% to +13.96%.
* One buffer per submission ranged from −0.67% to +6.08%, with nine
  regressions across twelve comparisons.

Neither result justifies changing production defaults. No cancellation,
timestamp profiling, or desktop qualification is claimed for the patches.
