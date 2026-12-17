## Final renderer migration inventory

Audit bases: quality #18 at 37c073c91cb991f10c9f560b188d2ba20e4903c2 and installed Selune tree 799cd0cdba2be6831e43a3db55238bd4b7e5d5cb. Distinguish request fields from the actual executor id in the returned frame. The CAD viewport stays outside this migration.

| Entry | Existing behavior | Migration status |
|---|---|---|
| Selune single Render, Check, shot batch | Ribbon calls single_image_params. Eligible automatic shots and explicit Penumbra submit wavefront_v2. Unavailable device could return None and delegate to the existing method. Custom presets and authored choices may bypass automatic selection. | The automatic dispatch belongs to #16. Keep configuration intact on refusal. |
| Native GPU still, GPU shots and GPU batch on #18 | image_request built typed or runtime settings for gpu-path. | Pin the request to wavefront_v2 after lighting filters. Keep the viewport adapter, use a separate compute device. No RT feature required. |
| Animate MP4 in installed Selune | animation_video.rs registers the shared host on a pose scratch session, sets wavefront_v2, waits for completion and encodes. | Source inspection only. Confirm executor per frame and verify motion before release. Not present on isolated #18. |
| CLI render | Typed gpu_path and --progressive opened the old tracer. CPU and raster setups used a CPU host. | GPU branch registers Penumbra only. Verify resolution and completed executor before writing. Legacy CPU and raster jobs still explicit compatibility work. No standalone MP4 entry found in the inspected CLI. |
| Headless MCP and direct JSON | --render-gpu installs gpu-path, bridge uses the running session. Engine filters out Wavefront without an explicit request. | Separate compatibility migration still needed. |
| Export of completed still | render.export writes an existing result. Regrade uses the retained master. | Preserve previous output and provenance. Do not count regrade as a new Penumbra render. |

### Retirement gates

* cpu-product raster: retain camera and framing, alpha, outlines and technical output fixtures. Compare against Penumbra before removing raster finals.
* cpu-raytrace: retain scene extraction, lighting references, progressive budgets and legacy preset round trips. Explicitly diagnose features without equivalents. Keep independent reference tests.
* gpu-path: retain verified numerical tests, denoise guide and mask semantics, and supported optical comparisons. Penumbra already has GGX, SSS transport, tiled film and EXR. Denoising, clamp controls, large-scene admission and refraction parity still need proof. Do not copy the path executor as a compatibility layer.
* Penumbra is wavefront-v2-experimental. Whole and tiled are internal layouts. An unsupported request is a failure, even when another executor could produce a PNG.

Do not remove the legacy implementations, promote the installed build or treat an untested consumer as covered by this slice.
