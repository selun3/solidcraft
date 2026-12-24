# Mute a movement in Animation

Select the joint axis in **Properties** or click its track label in the Animation timeline.
Enable **Mute in Animation**. The track still shows its keys and accepts edits. Clear the
checkbox to restore playback. **Lock** independently protects keys against retiming.
Undo and redo apply to the mute setting, and saving the design keeps it.

The preview, CAD animation export and Penumbra video omit the selected drive. Other joints,
mechanical constraints, configuration changes and presentation effects can still move a part.
An independent exploded view keeps playing even if all joint drives are muted. Physical
study playback through `motion.play`, traces and motion analysis still use every drive.

For automation, send an isolated `motion.study` edit using the current session revision and
the saved joint id and zero-based axis index from `motion.list`. For example, for study 7
at revision 12 and joint 4:

```json
{"study":7,"mute_movement":{"revision":12,"joint":4,"index":0,"muted":true}}
```

A muted key in `motion.list` has `animation_muted: true`. When replacing keys, omission
preserves the flag for an existing joint and axis. A new track starts active unless
explicitly muted. Removing the track removes its mute setting.

## Opening a study in another version

Older studies open with every track active. Versions that predate movement mute
play all tracks, including muted ones. Avoid reordering or removing tracks and
saving in those versions. They may preserve unknown fields by list position,
which can move the mute setting to another track or discard it.
