# Penumbra native video output

The native video worker accepts three explicit profiles. A caller in the
desktop application can use `animation_video::open_picker_for_profile`
with the same selection, name, frame span and options as `open_picker_in_range`,
plus a `VideoProfile`. The current Animation button continues to request MP4.
There is no new workspace or format selector.

| Profile | Background | Video | Captions |
| --- | --- | --- | --- |
| SceneMp4 | Scene | H.264, YUV 4:2:0 | mov_text |
| CoverageWebm | Coverage | VP9, YUVA 4:2:0 | WebVTT |
| CoverageMov | Coverage | QuickTime Animation, ARGB | mov_text |

All profiles render the same 24 fps half-open time range on Penumbra. The
worker keeps the saved setup unchanged. It checks the destination again
before encoding and only links the complete file into place if the name
is still free. The worker validates the extension both before requesting a host
and in the worker. Use an absolute local path with even dimensions of at
least 16 pixels per side. The output window can contain 1–3600 frames.

Coverage uses straight alpha on PNG input. A modeled floor is geometry and
will remain visible. A transparent Final shot can instead supply a virtual
horizontal receiver in its saved GPU job options. For example, with a product
entirely above Z = -30 mm and a camera looking down:

```json
{
  "method": "gpu_path",
  "transparent_background": true,
  "options": {
    "shadow_catcher": {
      "center_mm": [4, 0, -30],
      "half_extent_mm": [70, 70],
      "opacity": 0.375
    }
  }
}
```

With scene lighting, the coverage profiles retain this rectangle in world
coordinates. Keep it below every exported pose. A blocked sample from the
implicit sun adds alpha with the specified opacity (0 to 1, default 1).
The receiver contributes no product illumination. Use opaque, untextured
bodies without stage panels, an HDR environment, a studio preset or an active
light track. Scene MP4 removes the receiver from its temporary job only.
The saved shot keeps its receiver for subsequent transparent exports.

Physical glass transmission and incompatible display effects require a scene background.
A dissolve weights the two display colours by their coverage. Neither
transparent video profile is a linear EXR master.

For WebM, the worker separates alpha before the colour conversion and
reattaches the original mask. It asks FFmpeg to reject pixel format
substitutions. Colour subsampling can change high-contrast edges even in
VP9 lossless mode. Playback requires an alpha-aware decoder. Some decoders
produce opaque frames despite an alpha tag. To check the actual alpha plane
with FFmpeg, select the decoder before opening the input.

```sh
ffmpeg -c:v libvpx-vp9 -i movie.webm -vf alphaextract -frames:v 1 alpha.png
```

MOV uses the QTRLE codec for exact eight-bit channels on compatible tools.
Files can be large. Browser or device support must be verified separately.

The ignored native test
`native_coverage_video_preserves_alpha_motion_and_captions` requires the
Penumbra GPU host and FFmpeg with libvpx-vp9, QTRLE and subtitle support.
It decodes the trimmed motion, checks matching alpha in both containers,
detects a static mask, and reads back the captions.

The ignored native test
`native_video_shadow_catcher_moves_in_both_coverage_profiles` exports the
same four hinge poses with a zero-opacity control and a weighted receiver.
It compares the decoded WebM and MOV alpha planes, checks that the extra
coverage moves and verifies the opaque MP4 path using the same saved shot.
