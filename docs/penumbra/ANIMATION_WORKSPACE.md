# Animation Workspace: Opus-first slice

This is a focused companion to Judith's [Animations RFC #8330](https://github.com/tangency-labs/solidcraft/issues/8330), not a change to that discussion or a commitment to implement every idea in it. The first useful workflow is an existing Opus V shot with a moving camera, one or more lights, and independent motion channels for the rotor and vehicle. It does not need a third rendering pipeline or a general-purpose animation editor.

## Product boundary: all motion is authored in SolidCraft

Opus is an acceptance model, not an exception or an animation runtime.
Every deliverable Opus shot must be authored and editable through
SolidCraft Animation Workspace and its commands. Reuse native joints,
motion studies and exploded views. Add generic Workspace tracks for
camera and lights and, if the car needs a route or suspension control the
existing joint/study tools cannot express, add a native reusable path or
driver track. Keep that track integrated with joints and the same shot
clock. Do not silently substitute scripted object coordinates.

The production boundary is an immutable evaluated SolidCraft frame:
stable occurrence identities and their joint/assembly poses, a transient
named exploded view when enabled, the active camera and evaluated light
values. SolidCraft owns editing, interpolation, constraints, timeline
and persistence. Penumbra consumes the evaluated frame and renders it
using the same machinery as a still; it has no Opus-specific knowledge
or animation solver. Preview, scrub, export and automation use the same
non-mutating evaluator rather than divergent pose logic in a widget.

Acceptance pairs each Opus feature with a small unrelated CAD model.
A hinge, an exploded service assembly and a camera/light study must
work through the same authoring, reopen, cancel and render entrypoints.
Historical generated Opus poses may remain independent test oracles;
they are not production authoring, playback or export inputs.

## Minimal controls

| Control | Implementation target |
| --- | --- |
| Play / Pause | Advance the same frames that scrubbing and export evaluate. Preview can skip display frames under load but cannot retime the final sequence. |
| Timeline | One scrubber with frame/time display, in/out stops for draft checks, and read-only lanes showing camera, lights, objects, and exploded motion. The first slice can select existing native studies and views plus simple camera/light keys; a general-purpose curve editor is optional. |
| Explode | Select an existing exploded view by stable ID; preview opened or open-and-return. Do not invent directions, mutate the assembly, or imply simulated physics. |
| Export | Draft PNG sequence for review, or qualified Final EXR sequence. A video or contact sheet is a separate derivative. Report frame progress and cancellation without declaring incomplete output finished. |

The initial Opus output preset is one minute at 24 fps and 3840 × 2160, or 1,440 frames. One active camera may change its parameters and target across shots and editorial cuts; camera selection need not be generalized yet. Compare the opening, optical bench, rotating assembly, car-follow and closing sequence with the existing [storyboard evidence in the development umbrella](https://github.com/tangency-labs/solidcraft/pull/26356). FSR, frame interpolation and dynamics are outside this first slice.

### Existing SolidCraft UI to reuse

The [current workspace switcher](https://github.com/tangency-labs/solidcraft/pull/19539)
intentionally lists only Design, Drawing and Render. Animation already
has a reserved view kind and localized tab label, but the
[document activation rule](https://github.com/tangency-labs/solidcraft/blob/2843834139ff0fe15dbdba687759b1db3b54a454/crates/ui-egui/src/documents.rs#L1369)
does not enable it. Do not restore an inert workspace row. Activate it
when a real native timeline is wired.

Use the existing
[`ws_animate` icon](https://github.com/tangency-labs/solidcraft/blob/2843834139ff0fe15dbdba687759b1db3b54a454/crates/look/icons/design/svg/workspace/ws_animate.svg)
rather than redrawing it. Reuse shared playback transport and timeline
patterns from the
[Motion Study dialog](https://github.com/tangency-labs/solidcraft/blob/2843834139ff0fe15dbdba687759b1db3b54a454/crates/ui-egui/src/dialogs_motion.rs#L954),
and the native named Exploded View controls and export commands.
The older
[exploded-step mockup/implementation draft](https://github.com/tangency-labs/solidcraft/pull/3840)
is closed without merging; its timeline and gizmo are not a landed
Animation Workspace design.

## Reuse and integration boundary

- Keep the CAD viewport's animation export as it is. The current [motion exporter](https://github.com/tangency-labs/solidcraft/blob/main/crates/engine/src/cmd/motion_animation.rs) already evaluates an exploded view, a joint or a motion study on a copy, with camera evaluation and GIF/APNG/PNG sequence output. Share its non-mutating pose and camera logic; do not make Penumbra use its display-pixel output or inherit its sequence limits. The existing schema's 1,000-frame bound cannot deliver the 1,440-frame target.
- Keep the animation evaluator outside the UI. Bind document identity, scene generation, track revision and an immutable Render Workspace settings revision. Resolve stable IDs for the active camera, selected lights, named view and occurrences once; reject missing or ambiguous dependencies. The prototype checks ID shape and uniqueness, not whether IDs exist in a document.
- Evaluate camera, light and instance values from the same rational frame clock and immutable tracks for play, scrub and export. The evaluator should compose native joint studies and existing exploded-view transforms, returning overrides for a transient render snapshot, never committing CAD commands. Make an overlapping transform from two authored lanes a preflight error, not a last-write-wins policy.
- Map the frame snapshot to the same Render Workspace adapter and resolved Penumbra backend as a still. Reuse prepared geometry across frames where possible. Preview cancels or drops superseded work and must not queue scrubs behind Final. Final starts with conservative backend and disk preflight, then uses a bounded queue and unmodified sequence settings. Bind each native preflight, start and status receipt to its exact derived frame generation and job; do not treat the base snapshot generation alone as proof that a frame's overrides were applied.
- Stage complete per-frame EXRs and an immutable frame ledger before encoding. Re-read and hash each staged file, independently from recorded hashes. A cancelled job keeps its staging set private; future resume must match the exact snapshot and validated artifacts. Keep raw EXR masters; exposure/display transform, any qualified temporal denoising and MP4 encoding produce explicitly separate derivatives. Do not launch the final film while full-scene native Final remains unqualified.

## Implemented and tested in this draft

Run `node --test tools/penumbra/animation_workspace.test.mjs`. The transport-neutral model in `tools/penumbra/animation_workspace.mjs` uses exact integer frame/fps pairs and a half-open sequence. Explode-open ends at full separation; open-and-return requires an even frame count, reaches full separation at its exact middle frame, and omits the duplicate assembled endpoint. The model rejects a stale document/track/render revision, ambiguous selections and unnecessary Final export. The Final qualification record is an adapter seam, **not** a new RPC or a capability request: the trusted adapter must obtain the scoped grant from actual native preflight. It is not safe to accept the record from untrusted input. The separate receipt check refuses partial, misordered, wrong-revision, wrong-format or hash-mismatched sequences.

There is no new workspace registration, timeline widget, document serialization, motion evaluator adapter, encoder, or delivered video in this slice. Native pose/lights integration, per-frame job binding, disk/renderer preflight and real cancellation need desktop wiring and an authentic short Opus proof before the 4K run. Keep image quality gates separate from storyboard checks.

## Experimental desktop entry

Start with `SOLIDCRAFT_EXPERIMENTAL_ANIMATION=1` and the normal focused-view workspace layout enabled. The workspace switcher shows Animation with the existing `ws_animate` icon. Select a saved motion study to open its native timeline, play/pause, scrub and edit the existing joint keys. The native Exploded View tool supplies its editable preview. Export uses the existing viewport GIF/APNG path on a scratch copy; it selects saved studies or named exploded views by ID, and the latter can come apart and back together. The original design is not modified by export and a file chooser cannot silently change the source design.

The fork consolidation adds an Export ribbon tab with CAD and Penumbra output choices, shared resolution and quality identities, and searchable native Render Studios. CAD keeps the existing viewport export. Penumbra MP4 evaluates saved native motion on a scratch copy, uses the shared native image host and stages an atomic video file. Pause occurs at completed frame boundaries; cancellation does not publish an incomplete file. The experimental flags remain required. Camera and light authoring, clip composition, resumable frame sequences and the film remain separate work. The initial 800 × 500 output size is retained by default.

For Penumbra MP4, the Start and End marks select an inclusive-In/exclusive-Out interval at the existing 24 fps. The solver retains the original timeline duration. Clear the marks to export the whole clip. The preset-generated Studio ground is fitted once to the swept visible product bounds of the selected output frames; Scene lighting and its authored stage are unchanged. During the initial host preparation the Export ribbon shows the pending operation and its cancel control. CAD viewport export retains its existing full-clip behavior.

The consolidated candidate is a draft. Source-level integration does not qualify the native export, performance, or image quality on its own; exact-head native tests, captures and GitHub checks must be recorded separately.

The workspace timeline includes play/pause, loop, start/end and single-step navigation, time display, and scrubbing for saved studies and named explosions. Edit joint keys opens the existing native Motion Study editor at the selected time. The foreground timeline reuses the native evaluator on a scratch session, coalesces outstanding requests and rejects stale poses. Playback uses up to 121 samples while retaining source duration. Paused inspection requests the exact source frame for clips up to 3,600 frames; longer clips retain sampled inspection. The monitor reports resolving, exact or sampled status and displayed/requested time. These preview policies do not change native export limits or the solver. The workflow reference is the [Fusion Animation overview](https://help.autodesk.com/cloudhelp/ENU/Fusion-Animate/files/GUID-25E6D2E0-8057-4BFF-93B3-E7AEE2C4404A.htm); SolidCraft retains its own icons and assembly semantics.


### Editor layout and key editing

The experimental Animation view owns one native monitor in its upper-right area,
with an aspect-fitted picture, adjustable splitter, maximize/restore control
and a lower timeline spanning the editor width. The upper-left reuses the
native Browser and contextual Properties; narrow layouts combine them as tabs.
While a native tool or dialog is active, the ordinary host layout remains
available. No second viewport or renderer is instantiated.

The Animate, Edit and Export tabs share the same workspace state. The timeline
has a single vertical lane scroller, fixed transport and ruler, and a bottom
time navigator. Drag either navigator end to change the visible time span,
drag its body to pan, and double-click or press Home to fit. Arrow keys pan;
Shift/Ctrl with arrows move the ends, and Alt with arrows changes zoom.
The navigation interval is independent of the MP4 export In/Out marks.

Movement keys support pointer selection, Ctrl/Cmd toggling and Shift range
selection on the same track. Drag a selected key to offset selected keys;
the Edit tab and Properties provide frame-offset and scale fields. Snap rounds
drag offsets to whole frames. The native retime command validates the source
study, key identities, bounds, collisions and order, preserves payloads and
commits one undoable transaction. The local track lock prevents retiming
through these controls; it does not mute motion or disable the separate native
Motion Study editor. A track can be selected in the lane gutter or Properties.
Escape cancels an uncommitted drag. The export tab retains its existing
backends, shows disabled-action reasons and identifies the range and duration;
the monitor exposes an active MP4 job link.

Use Copy in the timeline header or Movement properties to hold a selection
of keys, including ranges across unlocked tracks. The count shows how many
keys are on this local clipboard. Move the playhead and use Paste to place
the earliest copied key at the cursor. The other keys retain their relative
timing and original tracks. You can change selection or paste repeatedly.
Each successful paste selects the new keys and creates one undo step.
Collisions and edits that would split an authored curve are rejected as a
group. Changing study or view, undoing, or performing a different document
edit invalidates the copy. These controls leave CAD and system clipboards
untouched.

Visibility authoring, general track muting and arbitrary curve editing remain
separate integration work. Source tests and compiler checks must be reported
separately from desktop screenshots, runtime interaction, GPU export and CI.

### Compact editing and interpolation

The Edit ribbon owns movement track Add/Edit/Delete. Export exposes the MP4 In/Out controls through the effective range summary dropdown. The timeline reserves the scrolling body for tracks, with a compact Movement disclosure in the header. Dense key clusters use the same representative for paint and pointer hit testing; a selected exact key replaces its bin representative and hover identifies clustered keys. Focused lanes support Enter/Space nearest-key selection and Shift+Arrow native key range selection. Fractional cursor positions report sampled rather than exact poses. Small monitors omit the full CAD orientation gizmo but retain navigation. Properties shows the existing native outgoing easing curve and can edit one exact segment through the guarded motion.study transaction; formula segments are displayed but never overwritten.

### Authored camera keys

A Motion Study can store named full-camera keys at normalized times. Edit opens Camera keys in Properties; capture uses the inspection view, and Insert cut holds the previous key until the new key. The inspector supports exact time, target, yaw/pitch/roll, distance, FOV, outgoing easing and removal. The monitor can review the output camera without overwriting the inspection view; playback follows the saved track. The CAD animation exporter uses saved cameras unless explicit transient camera_keys are supplied. Penumbra uses saved cameras instead of the selected shot's fixed camera (the shot still supplies lighting and other render settings), sampling by absolute frame/full timeline including trims. Projection/frame changes require Step. Format additions omit empty tracks on legacy studies. Light tracks remain separate work.

### Camera clips and markers

Edit camera metadata opens Camera keys, Camera clips or Markers in Properties. Convert authored keys to an immutable camera source across the full study, or place a frozen inspection-view clip of a chosen duration. The shared timeline supports dragging the clip body and start/end grips; split at the playhead preserves source coordinates. Delete removes the placement and releases unused sources; gaps restore the base output view, adjacent clips are half-open, and the final full-study endpoint retains the terminal camera. Stable clip/source IDs are never recycled. Named markers are persisted annotations with exact frame positions, independent of export range; they participate in key navigation but do not modify geometry or exports. Native study edit commands validate ownership, revision, duration, conflicts and metadata on save/reopen.


### Camera crossfades for Penumbra MP4

Select the incoming camera clip in Properties. When its start touches the previous clip’s end, choose a duration from two frames to the length of the incoming clip and apply Crossfade. A diagonal on the timeline marks the interval. Remove the transition before moving the clips apart. Deleting either placement also removes its transition. Duplicating a clip shares the source curve and leaves transitions on their original boundaries.

The cut time belongs to the incoming clip. At that time the picture still shows the outgoing terminal camera. During the fade the assembly advances in both views, while the incoming camera follows its authored path. The output mixes finished PNG channels linearly in display space. At the end of the fade only the incoming picture remains. An export starting within a fade uses the original study time. Two distinct views render serially, so mixed frames may take about twice as long. Pause takes effect after both pictures have been combined and sent to the encoder.

The interactive CAD monitor shows the incoming camera with an MP4 percentage indicator during review. It does not composite images. The transition applies to Penumbra MP4 only. Existing studies without transitions omit the optional crossfades array.

### Timed captions

In Markers, enter a label, set its start frame, tick Show caption in monitor and MP4, and choose a duration. Apply saves it in the motion study. Clearing the checkbox turns the caption back into a bookmark. Existing markers remain bookmarks unless explicitly enabled. Captions share a single lane and must stay within the study, last at least one frame, and avoid overlapping each other. Ordinary bookmarks may fall within a caption.

The lower edge of the Markers row shows caption intervals. Click a band to select its marker. Drag its right edge to change the duration, then release to save one undoable edit. Escape cancels the drag. Snap rounds the change to whole frames. The edge stops at the next caption or the end of the study. If the end is outside the visible range, zoom out or pan to it. The diamonds above the bands still select individual markers, including bookmarks inside a caption.

During review the monitor follows the pose actually on screen. MP4 export includes a selectable default mov_text subtitle stream when any caption is visible in the selected frames. The player controls subtitle visibility and styling. In and Out clip this stream along with the video. The rendered pixels stay unchanged. These captions are screen text and do not attach to model geometry.

### Demonstrate a joint with a camera orbit

In Quick Create, set the duration and open Demonstrate Motion. Choose the axis
alone or its orbit variant. Both use the current playhead. The combined option
adds a full revolution around the inspection target while the joint moves out
and back. At half time the joint reaches its peak and the camera faces the
opposite side. The two tracks remain independently editable. One undo removes
both. Existing camera keys or an overlapping camera clip hide the orbit choice.

### Animated directional light

In Animation, choose Edit, open the Camera keys menu and select Lights.
At the playhead, set intensity (0–64), world azimuth and elevation, then
Apply. Add a second key at another time. Click a diamond on the Lights lane
to edit or delete it. Moving the playhead discards an unapplied draft.

The track adds one white directional light to Penumbra MP4. Positive Z is
up. Zero azimuth points toward +X and 90 degrees toward +Y. Elevation is
measured from the XY plane. Angles interpolate without wrapping, so 0 to
360 authors a complete revolution. Values hold before and after the keys.
The CAD monitor reports the sampled values for the displayed pose. The
lighting itself is evaluated in Penumbra. Both cameras in a dissolve share
the same absolute sample, including when In or Out cuts into the shot.

A full directional rig cannot accept another light. Remove one source or
choose a different shot. No key changes the saved still setup. The study
command accepts light_keys as an ordered array of step, intensity, azimuth
and elevation objects. Omitting it preserves the track. An empty array
removes the light. Legacy studies omit the field until a key is added.

### Mute the animated light

In Animation → Edit → Lights, select **Mute this light** after creating
a key. The monitor hides the sampled light values and the Penumbra MP4
uses the original lighting rig. The keys remain on the timeline and
can still be edited. Uncheck the box to restore their effect. This setting
belongs to the motion study and participates in undo and redo.

Pass `light_muted` as a boolean to `motion.study`. Omitting the flag
preserves the current state. Removing the last light key resets mute.
Muting an empty track is rejected. Unmuted studies omit the field in
saved documents and in `motion.list`.

### Placement visibility

In Animation → Edit, choose Show/Hide. Choose a placement, move the
playhead and apply a Hidden key. Uncheck Hidden and apply at a later
time to release that mask. Delete removes the selected placement's key
at the cursor. A child release respects a hidden parent and any hide
already set in the browser. Physical motion continues while hidden.

For a study with at least four steps, a mask on child 5 inside parent 2
can be written with this example payload for `motion.study`. Substitute
the IDs from your own assembly.

```json
{
  "study": 8,
  "visibility_keys": [
    {"step": 1, "path": [2, 5], "hidden": true},
    {"step": 4, "path": [2, 5], "hidden": false}
  ]
}
```

The array replaces the whole track. Omit it to preserve the track or
send an empty array to clear it. Sort by step and then by numeric path
in lexicographic order. Each step and path pair must be unique. A track
accepts up to 4096 keys with paths of 1–128 occurrence IDs. Each key
holds through subsequent frames until changed, including when export
starts inside a hidden interval. A frame with every placement hidden
retains its position in the video.
