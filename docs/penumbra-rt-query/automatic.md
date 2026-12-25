# Compare automatic traversal in the isolated benchmark

This experiment asks whether one process can select both types of Vulkan
ray query without a scene-specific override. It requires the existing
test-only token, a fresh eligible adapter and compatible limits.
The installed app and ordinary CLI do not provide that token.

In the isolated fixture set `SOLIDCRAFT_EXPERIMENTAL_RT=1`,
`SOLIDCRAFT_EXPERIMENTAL_RT_LEAVES=auto` and
`PENUMBRA_BENCH_DIAGNOSTICS=1`. The selection is fixed when opening the
device. Reopen it to change modes. The values `1` and `0` for the leaves
setting retain the manual box and triangle probes for controls.

|Source geometry|Minimum total triangles|First choice|
|---|---:|---|
|Opaque|65,536|Procedural leaf boxes|
|Transmissive|8,192|Mesh triangle candidates|

These powers of two separate two measured large workloads on one machine
from the small stress cases. They are hypotheses for comparison. They
are not calibrated break-even points. A small scene may benefit and a
large scene may lose, particularly on a cold pipeline. No device or
driver allowlist is implied.

An ineligible source or a source below the threshold takes ordinary
Penumbra without a query allocation. Recovery can still require a
conservative reservation. The final camera, packed count and shader
guards remain in force. If they veto a candidate the renderer does not
promote the other hardware mode. An unconfirmed submission or device
loss still ends the attempt.

Use a separate ordinary run on each input. Check the effective route
in the diagnostics, compare input and output hashes and the preparation
estimate, then separate cold results from ABBA and BAAB wall times.
Include a small optical and opaque case, an incompatible traversal and
a launch without the token. Discard samples with unexplained route
changes. A route record proves setup, not the share of rays accepted.
