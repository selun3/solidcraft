# Resume an exact intersection replay instead of restarting traversal

A candidate for experimental evaluation, not a software change. Today the fast traversal can encounter an ambiguous ordered crossing, mark the ray, and let the exact pass restart its tree walk. If the fast pass reaches the same traversal state as the exact path up to that ambiguity, store its pending nodes, leaf cursor, best hit, tie state and generation. An exact comparator can reevaluate the ambiguous candidate and continue at that point. Capture every field that changes traversal or medium semantics; otherwise fall back to the original replay. The simplified reference exercises ordered rational distances, ties and stale checkpoint rejection, but does not model Penumbra's shading or medium state.

In 15,600 synthetic traversal comparisons, 8,063 checkpointed paths returned the exact same winner and tie state. The saved prefix represented 31.1% of candidate visits otherwise repeated in those replay paths. Stale ray or generation tickets were rejected in all 16,126 negative checks. This is a count, not GPU timing.

Separate diagnostic from one real 4K-sensor tile, 32 spp, 8 bounces: 124,354 replay marks out of 3,159,621 live ray visits (3.94%). Dense replay launches 131,072 workgroups at the full tile width, or 49,474 if clipped to the sampled live populations. Hypothetical ideal compaction needs 2,061 groups; this excludes synchronization, packing, irregular memory traffic, and traversal costs. Full 160-byte checkpoints at the maximum observed per-step load would need about 353 kB of bounded scratch for that tile. A GPU experiment still has to compare restart+dense, restart+compact, and resume+compact. Reuse an existing record when safe; fall back before overflow. Do not select solely on counts until measurements establish a crossover.

## Consolidated evidence (2026-12-14)

The text above records the initial proposal. Subsequent research measured an
experimental 32-byte checkpoint, rather than the hypothetical 160-byte
general checkpoint. See [native control](native-control.md),
[independent holdouts](holdouts.md) and [full 4K frame](full-frame.md) for
the observed timings and matching per-arm receipts. These are historical
measurements from an isolated research binary, not the current PR HEAD.

Run `python3 reference.py` for the standalone synthetic proof; its output
should match the synthetic fields of `reference-receipt.json`.
`research-transform.py` is an archival source transformation for a specific
research harness and is deliberately not executed or built by the product.
It requires the retained-crossing / protected RT research implementation,
not the current main checkout. Do not execute it against a production tree.
The nearest-hit discrepancy in the protected RT versus classic comparison
remains a separate unresolved issue; exact parity between two RT replay
arms does not resolve it.

Private scene assets, raw renders, binaries and machine paths are excluded.
