## Final renderer migration inventory

Audit bases: quality #18 at 37c073c91cb991f10c9f560b188d2ba20e4903c2 and installed Selune tree 799cd0cdba2be6831e43a3db55238bd4b7e5d5cb. Distinguish request fields from the actual executor id in the returned frame. The CAD viewport stays outside this migration.

| Entry | Existing behavior | Migration status |
|---|---|---|
| Selune single Render, Check, shot batch | Ribbon calls single_image_params. Eligible automatic shots and explicit Penumbra submit wavefront_v2. Unavailable device could return None and delegate to the existing method. Custom presets and authored choices may bypass automatic selection. | The automatic dispatch belongs to #16. Keep configuration intact on refusal. |
| Native GPU still, GPU shots and GPU batch on #18 | image_request built typed or runtime settings for gpu-path. | Pin the request to wavefront_v2 after lighting filters. Keep the viewport adapter, use a separate compute device. No RT feature required. |
| Animate MP4 in installed Selune | animation_video.rs registers the shared host on a pose scratch session, sets wavefront_v2, waits for completion and encodes. | Source inspection only. Confirm executor per frame and verify motion before release. Not present on isolated #18. |
| CLI render | Typed gpu_path and --progressive opened the old tracer. CPU and raster setups used a CPU host. | GPU branch registers Penumbra only. Verify resolution and completed executor before writing. Legacy CPU and raster jobs still explicit compatibility work. No standalone MP4 entry found in the inspected CLI. |
| Headless MCP and direct JSON | --render-gpu installs gpu-path, bridge uses the running session. Engine filters out Wavefront without an explicit request. | Headless --render-gpu now registers Penumbra. Direct progressive requests pin it when registered. A bridged app still depends on its installed host. |
| Export of completed still | render.export writes an existing result. Regrade uses the retained master. | Preserve previous output and provenance. Do not count regrade as a new Penumbra render. |

### Retirement gates

* cpu-product raster: retain camera and framing, alpha, outlines and technical output fixtures. Compare against Penumbra before removing raster finals.
* cpu-raytrace: retain scene extraction, lighting references, progressive budgets and legacy preset round trips. Explicitly diagnose features without equivalents. Keep independent reference tests.
* gpu-path: retain verified numerical tests, denoise guide and mask semantics, and supported optical comparisons. Penumbra already has GGX, SSS transport, tiled film and EXR. Denoising, clamp controls, large-scene admission and refraction parity still need proof. Do not copy the path executor as a compatibility layer.
* Penumbra is wavefront-v2-experimental. Whole and tiled are internal layouts. An unsupported request is a failure, even when another executor could produce a PNG.

Do not remove the legacy implementations, promote the installed build or treat an untested consumer as covered by this slice.

### Polished glass regression

![Geometric shading on the left and guarded CAD normals on the right](polished-cad.png)

Use the unchanged private glass setup at 3200 × 2000, 320 spp, depth 12.
Keep the saved camera, lights, seed and output transform. Run the entire image.
The first failure observed at (2414,588), sample index 116, was followed
by another at (836,426) when smooth refraction used only incident grazing
to select the origin correction. Check both pixels and inspect transmitted
edges across both spheres. A successful export alone missed visible bands
in 06bae846fa66e60d50fbb5856a919870aea53d55. Require the wavefront executor
in the receipt and finite linear RGB in EXR. Compare absolute differences
in decoded 8-bit RGB against the original gallery reference, which is a
visual baseline, not a physical oracle. On 57e27f60124b06abecea306474ee5c005dd25883
the mean changed from 3.996 to 2.553 and the 99th percentile from 66 to 13.
These are observations for this image only.

### Opaque display reconstruction

![Reference on the left, Penumbra on the right](polymer-comparison.png)

The three-pass GPU a-trous kernel is shared source. Penumbra supplies its own
camera, scene BVH and first-hit guides. Display bands span the sensor width
and include 14 halo rows on each side for the 2 + 4 + 8 tap radii. Write the
raw EXR scanlines before display filtering. Keep unavailable guide modes
explicit at admission. This port covers default, opaque, untextured pinhole
jobs at 1x. It does not reconstruct reflected or refracted endpoints.

On 99cfbed8174c11c177d72b6b971d2ea3e8227263 the unchanged polymer setup
completed in 111.703 s wall time, RX 9070 XT, Vulkan compute, 3200 × 2000,
256 spp, depth 12. Mean absolute RGB8 difference from the original gallery
reference was 1.270, p99 3, max 113. This is a cross-renderer comparison,
not an isolated denoise benchmark. Check the exported executor as well as
preflight. The reference is not a pass from Penumbra.

    solidcraft-cli render polymer.sc --setup 'Optics | Penumbra' --out new.png
    solidcraft-cli render polymer.sc --width 320 --height 200 --samples 4 --max-depth 4 --seed 91 --out default.png

The second command exercises the default CLI route, not the saved camera.
Explicit typed CPU jobs are still legacy requests and remain a retirement blocker.
