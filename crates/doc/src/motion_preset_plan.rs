//! Private authored-preset placement compiler. This deliberately does not own
//! document mutation, solver dependencies, sample values or storage.

const MAX_GROUP_TRACKS: usize = 32;
const MAX_GROUP_KEYS: usize = 10_000;
const MAX_STEPS: u32 = 100_000;
const MAX_TITLE_BYTES: usize = 128;
const MAX_PATH_DEPTH: usize = 64;

/// The caller must use exact document-local identities, not labels. A joint's
/// driven placements/linked dependent joints must also appear in its claims.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Channel {
    Camera,
    Movement { joint: u64, index: usize },
    Light { emitter: u64, occurrence_path: Vec<u64> },
    Visibility { occurrence_path: Vec<u64> },
    Transform { occurrence_path: Vec<u64> },
}

fn valid_path(path: &[u64]) -> bool {
    !path.is_empty() && path.len() <= MAX_PATH_DEPTH && !path.contains(&0)
}

/// Visibility or transforms on a parent matter to the appearance/placement of
/// a child. Other channels have exact identity: a light's canonical path and
/// its emitter distinguish two separate placements of the same assembly.
fn conflicts(a: &Channel, b: &Channel) -> bool {
    use Channel::{Transform, Visibility};
    match (a, b) {
        (Transform { occurrence_path: p }, Transform { occurrence_path: q })
        | (Visibility { occurrence_path: p }, Visibility { occurrence_path: q }) => p.starts_with(q) || q.starts_with(p),
        _ => a == b,
    }
}

fn valid_channel(channel: &Channel) -> bool {
    match channel {
        Channel::Camera => true,
        Channel::Movement { joint, .. } => *joint != 0,
        Channel::Light { emitter, occurrence_path } => *emitter != 0 && (occurrence_path.is_empty() || valid_path(occurrence_path)),
        Channel::Visibility { occurrence_path } | Channel::Transform { occurrence_path } => valid_path(occurrence_path),
    }
}

/// Half-open activity: with an explicitly sampled restoration at the end,
/// adjacent layers may meet at the same tick without overlapping. Baseline
/// equality at a seam is checked by the camera/joint/visibility adapter, not here.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interval {
    pub start: f64,
    pub end: f64,
}

impl Interval {
    fn valid(self) -> bool {
        self.start.is_finite() && self.end.is_finite() && 0.0 <= self.start && self.start < self.end && self.end <= f64::from(MAX_STEPS)
    }

    fn overlaps(self, other: Self) -> bool {
        self.start < other.end && other.start < self.end
    }
}

#[derive(Clone, Debug)]
pub struct Claim {
    pub channel: Channel,
    /// Permanent base drivers use the whole valid study span, not just between
    /// keys; their first and last values may be held by the native sampler.
    pub active: Interval,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track<K> {
    pub channel: Channel,
    pub anchors: Vec<(f64, K)>,
}

pub struct Recipe<K> {
    pub name: String,
    pub duration: f64,
    pub tracks: Vec<Track<K>>,
    /// Extra driven-property footprint produced by the actual scene adapter.
    pub dependencies: Vec<Channel>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owner {
    pub document: u64,
    pub study: u64,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlacedGroup<K> {
    pub owner: Owner,
    pub name: String,
    pub active: Interval,
    pub new_steps: u32,
    pub tracks: Vec<Track<K>>,
    pub claims: Vec<Channel>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    StaleOwner,
    Bounds,
    TransformDependenciesUnknown,
    SpanWouldChangeExistingPlayback,
    ChannelOverlap,
    InvalidAnchors,
}

pub struct Context<'a> {
    pub owner: Owner,
    pub checked_owner: Owner,
    pub playhead: f64,
    pub steps: u32,
    pub existing: &'a [Claim],
    /// False if a recipe's effective solved joint or occurrence footprint cannot be proved.
    pub dependencies_resolved: bool,
    /// True only when the adapter guarantees no pre-existing normalized-time data changes.
    pub can_extend_without_retiming: bool,
}

pub fn place<K>(context: Context<'_>, recipe: Recipe<K>) -> Result<PlacedGroup<K>, Refusal> {
    if context.owner != context.checked_owner || context.owner.document == 0 || context.owner.study == 0 {
        return Err(Refusal::StaleOwner);
    }
    let at = context.playhead;
    let active = Interval { start: at, end: at + recipe.duration };
    if context.steps == 0
        || context.steps > MAX_STEPS
        || at > f64::from(context.steps)
        || !active.valid()
        || recipe.name.trim().is_empty()
        || recipe.name.len() > MAX_TITLE_BYTES
        || recipe.tracks.is_empty()
        || recipe.tracks.len() > MAX_GROUP_TRACKS
        || recipe.dependencies.len() > MAX_GROUP_KEYS
    {
        return Err(Refusal::Bounds);
    }
    if !context.dependencies_resolved {
        return Err(Refusal::TransformDependenciesUnknown);
    }
    let finish = active.end.ceil() as u32;
    if finish > context.steps && !context.can_extend_without_retiming {
        return Err(Refusal::SpanWouldChangeExistingPlayback);
    }
    let channels: Vec<_> = recipe.tracks.iter().map(|t| t.channel.clone()).collect();
    if channels.iter().chain(&recipe.dependencies).any(|c| !valid_channel(c))
        || context.existing.iter().any(|c| !valid_channel(&c.channel) || !c.active.valid())
    {
        return Err(Refusal::Bounds);
    }
    if channels.iter().enumerate().any(|(i, a)| channels[..i].iter().any(|b| conflicts(a, b))) {
        return Err(Refusal::ChannelOverlap);
    }
    let mut claims = channels;
    claims.extend(recipe.dependencies);
    claims.sort_unstable();
    claims.dedup();
    if claims.iter().any(|proposed| context.existing.iter().any(|old| active.overlaps(old.active) && conflicts(proposed, &old.channel))) {
        return Err(Refusal::ChannelOverlap);
    }
    let mut tracks = recipe.tracks;
    let mut points = 0usize;
    for track in &mut tracks {
        points = points.saturating_add(track.anchors.len());
        if points > MAX_GROUP_KEYS
            || track.anchors.first().map(|(x, _)| *x) != Some(0.0)
            || track.anchors.last().map(|(x, _)| *x) != Some(recipe.duration)
        {
            return Err(Refusal::InvalidAnchors);
        }
        let mut earlier = f64::NEG_INFINITY;
        for (tick, _) in &mut track.anchors {
            let time = at + *tick;
            if !time.is_finite() || time <= earlier || time < active.start || time > active.end {
                return Err(Refusal::InvalidAnchors);
            }
            earlier = time;
            *tick = time;
        }
    }
    Ok(PlacedGroup { owner: context.owner, name: recipe.name, active, new_steps: context.steps.max(finish), tracks, claims })
}

/// Placement of immutable source data. The original source tick zero keeps
/// the same timeline coordinate through trim and split; key evaluation is
/// independent of which fragment owns a particular timeline tick.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipPlacement {
    pub id: u64,
    pub source_id: u64,
    pub source_origin: f64,
    pub source_duration: f64,
    pub visible: Interval,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipRefusal {
    InvalidPlacement,
    OutsideSource,
    OutsideInterior,
    ReusedId,
    NoSourceFrame,
    Overlap,
}

/// The consumer must only use the source locator during a hold, never treat
/// a repeated image sample as a new discrete source event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClipSample {
    Authored(f64),
    HoldFirst(f64),
    HoldLast(f64),
}

impl ClipSample {
    pub fn tick(self) -> f64 {
        match self {
            Self::Authored(tick) | Self::HoldFirst(tick) | Self::HoldLast(tick) => tick,
        }
    }
}

impl ClipPlacement {
    fn source_end(self) -> f64 {
        self.source_origin + self.source_duration
    }

    fn valid(self) -> bool {
        self.id != 0
            && self.source_id != 0
            && self.source_origin.is_finite()
            && self.source_origin.abs() <= f64::from(MAX_STEPS)
            && self.source_duration.is_finite()
            && self.source_duration > 0.0
            && self.source_duration <= f64::from(MAX_STEPS)
            && self.source_origin < self.source_end()
            && self.visible.valid()
    }

    /// The 24fps native timeline has one CFR frame per integer study tick.
    /// Use the first and last *actually sampled* timeline ticks in the
    /// immutable half-open source; a fractional origin need not itself be a frame.
    fn source_frame_ticks(self) -> Option<(f64, f64)> {
        let start = self.source_origin.ceil();
        let end = self.source_end().ceil() - 1.0;
        (start <= end).then(|| (start - self.source_origin, end - self.source_origin))
    }

    fn sample_at(self, at: f64) -> Option<ClipSample> {
        if at < self.source_origin {
            return self.source_frame_ticks().map(|(first, _)| ClipSample::HoldFirst(first));
        }
        if at >= self.source_end() {
            return self.source_frame_ticks().map(|(_, last)| ClipSample::HoldLast(last));
        }
        Some(ClipSample::Authored(at - self.source_origin))
    }

    /// The one active placement at a split boundary is the right fragment.
    /// Always evaluate the original curve at the original local coordinate.
    pub fn playback_sample(self, at: f64) -> Option<ClipSample> {
        if self.valid() && self.visible.start <= at && at < self.visible.end { self.sample_at(at) } else { None }
    }

    pub fn playback_tick(self, at: f64) -> Option<f64> {
        self.playback_sample(at).map(ClipSample::tick)
    }

    /// Exporting a single selected fragment's terminal frame is intentional,
    /// not another owner of that tick when playing the full timeline.
    pub fn terminal_tick(self) -> Option<f64> {
        if !self.valid() {
            return None;
        }
        if self.visible.end == self.source_end() {
            return Some(self.source_duration);
        }
        self.sample_at(self.visible.end).map(ClipSample::tick)
    }

    /// Clip events to the intersection of real source and current placement.
    /// Adjacent fragment queries are half-open: summing them emits an event at
    /// the split exactly once. No part of a first/last held frame refires it.
    pub fn event_ticks(self, query: Interval) -> Option<Interval> {
        if !self.valid() || !query.valid() {
            return None;
        }
        let start = self.source_origin.max(self.visible.start).max(query.start);
        let end = self.source_end().min(self.visible.end).min(query.end);
        (start < end).then(|| Interval { start: start - self.source_origin, end: end - self.source_origin })
    }

    /// Existing strict trim (without requested over-extension).
    pub fn trimmed(self, visible: Interval) -> Result<Self, ClipRefusal> {
        if !self.valid() {
            return Err(ClipRefusal::InvalidPlacement);
        }
        let next = Self { visible, ..self };
        (next.valid() && next.visible.start >= self.source_origin && next.visible.end <= self.source_end())
            .then_some(next)
            .ok_or(ClipRefusal::OutsideSource)
    }

    /// Explicit non-rippling resize. Uncover real source first, then hold an
    /// endpoint if needed. The caller supplies conflicting placements by actual
    /// property, ignoring display-name/group separation. It never moves neighbors.
    pub fn resized_with_holds(self, visible: Interval, occupied: &[Interval]) -> Result<Self, ClipRefusal> {
        if !self.valid() || !visible.valid() || occupied.iter().any(|range| !range.valid()) {
            return Err(ClipRefusal::InvalidPlacement);
        }
        if occupied.iter().any(|range| visible.overlaps(*range)) {
            return Err(ClipRefusal::Overlap);
        }
        if (visible.start < self.source_origin || self.source_end() < visible.end) && self.source_frame_ticks().is_none() {
            return Err(ClipRefusal::NoSourceFrame);
        }
        Ok(Self { visible, ..self })
    }

    /// The persisted transaction reserves both placement IDs for the study and
    /// writes both fragments together. The original left ID may be retained.
    pub fn split(self, at: f64, left_id: u64, right_id: u64) -> Result<[Self; 2], ClipRefusal> {
        if !self.valid() {
            return Err(ClipRefusal::InvalidPlacement);
        }
        if !(self.visible.start < at && at < self.visible.end) {
            return Err(ClipRefusal::OutsideInterior);
        }
        if left_id == 0 || right_id == 0 || left_id == right_id {
            return Err(ClipRefusal::ReusedId);
        }
        Ok([
            Self { id: left_id, visible: Interval { start: self.visible.start, end: at }, ..self },
            Self { id: right_id, visible: Interval { start: at, end: self.visible.end }, ..self },
        ])
    }
}

const MAX_PLACED_CLIPS: usize = 1_000;
const MAX_STORED_FOOTPRINT: usize = 128;

/// Only placements live in the Edit transaction; actual typed source keys are
/// owned by another store keyed by source_id. Split shares that same source.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredPlacement {
    pub clip: ClipPlacement,
    pub footprint: Vec<Channel>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EditOperation {
    TrimOrHold { visible: Interval },
    Move { new_start: f64 },
    Cut { at: f64, new_right_id: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditRefusal {
    StaleOwner,
    MissingClip,
    BadStorage,
    UnprovenShift,
    Conflict,
    Placement(ClipRefusal),
}

fn blocked(channel: &[Channel], region: Interval, other: &[Channel], other_region: Interval) -> bool {
    region.overlaps(other_region) && channel.iter().any(|a| other.iter().any(|b| conflicts(a, b)))
}

fn validate_footprint(channels: &[Channel]) -> bool {
    !channels.is_empty() && channels.len() <= MAX_STORED_FOOTPRINT && channels.iter().all(valid_channel)
}

pub(crate) fn move_clip(clip: ClipPlacement, to: f64) -> Result<ClipPlacement, EditRefusal> {
    let delta = to - clip.visible.start;
    let shift = |v: f64| {
        let shifted = v + delta;
        (shifted.is_finite() && shifted - delta == v).then_some(shifted)
    };
    let (Some(start), Some(end), Some(origin)) = (shift(clip.visible.start), shift(clip.visible.end), shift(clip.source_origin)) else {
        return Err(EditRefusal::UnprovenShift);
    };
    let next = ClipPlacement { visible: Interval { start, end }, source_origin: origin, ..clip };
    if start.to_bits() != to.to_bits()
        || !next.valid()
        || clip.visible.start - clip.source_origin != next.visible.start - next.source_origin
        || clip.visible.end - clip.source_origin != next.visible.end - next.source_origin
    {
        return Err(EditRefusal::UnprovenShift);
    }
    Ok(next)
}

/// Prepare a complete isolated replacement. When applied to the authoritative
/// owner by an engine command, save it in one existing session/Undo transaction;
/// do not commit if the owner/scene dependencies or typed sources changed.
pub fn stage_edit(
    owner: Owner,
    checked_owner: Owner,
    original: &[StoredPlacement],
    external: &[Claim],
    id: u64,
    change: EditOperation,
) -> Result<Vec<StoredPlacement>, EditRefusal> {
    if owner != checked_owner || owner.document == 0 || owner.study == 0 {
        return Err(EditRefusal::StaleOwner);
    }
    if original.len() > MAX_PLACED_CLIPS
        || external.len() > MAX_GROUP_KEYS
        || external.iter().any(|old| !old.active.valid() || !valid_channel(&old.channel))
    {
        return Err(EditRefusal::BadStorage);
    }
    let mut ids = std::collections::BTreeSet::new();
    if original.iter().any(|item| !item.clip.valid() || !ids.insert(item.clip.id) || !validate_footprint(&item.footprint)) {
        return Err(EditRefusal::BadStorage);
    }
    let i = original.iter().position(|old| old.clip.id == id).ok_or(EditRefusal::MissingClip)?;
    let own = &original[i];
    let neighboring = original.iter().filter(|old| old.clip.id != id);
    let mut replacement = original.to_vec();
    let mut changed = Vec::with_capacity(2);
    match change {
        EditOperation::TrimOrHold { visible } => {
            let clip = own.clip.resized_with_holds(visible, &[]).map_err(EditRefusal::Placement)?;
            changed.push(clip);
            replacement[i].clip = clip;
        }
        EditOperation::Move { new_start } => {
            let clip = move_clip(own.clip, new_start)?;
            changed.push(clip);
            replacement[i].clip = clip;
        }
        EditOperation::Cut { at, new_right_id } => {
            if ids.contains(&new_right_id) || original.len() == MAX_PLACED_CLIPS {
                return Err(EditRefusal::BadStorage);
            }
            let [left, right] = own.clip.split(at, id, new_right_id).map_err(EditRefusal::Placement)?;
            changed.extend([left, right]);
            replacement[i].clip = left;
            replacement.insert(i + 1, StoredPlacement { clip: right, footprint: own.footprint.clone() });
        }
    }
    for clip in changed {
        if neighboring.clone().any(|old| blocked(&own.footprint, clip.visible, &old.footprint, old.clip.visible))
            || external.iter().any(|old| blocked(&own.footprint, clip.visible, std::slice::from_ref(&old.channel), old.active))
        {
            return Err(EditRefusal::Conflict);
        }
    }
    Ok(replacement)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(existing: &[Claim]) -> Context<'_> {
        let own = Owner { document: 7, study: 23, revision: 9 };
        Context {
            owner: own,
            checked_owner: own,
            playhead: 4.25,
            steps: 24,
            existing,
            dependencies_resolved: true,
            can_extend_without_retiming: false,
        }
    }
    fn recipe(channel: Channel) -> Recipe<u32> {
        Recipe {
            name: "Reveal interior".into(),
            duration: 7.5,
            tracks: vec![Track { channel, anchors: vec![(0., 1), (2.125, 0), (7.5, 1)] }],
            dependencies: vec![],
        }
    }
    #[test]
    fn exact_fractional_translation_and_stale_owner_refusal() {
        let c = context(&[]);
        let r = place(c, recipe(Channel::Camera)).unwrap();
        assert_eq!(r.tracks[0].anchors, [(4.25, 1), (6.375, 0), (11.75, 1)]);
        assert_eq!(r.new_steps, 24);
        let mut c = context(&[]);
        c.checked_owner.revision += 1;
        assert_eq!(place(c, recipe(Channel::Camera)), Err(Refusal::StaleOwner));
    }
    #[test]
    fn blocks_same_property_across_group_labels_but_allows_verified_adjacency() {
        let a = Channel::Visibility { occurrence_path: vec![4] };
        let b = Channel::Visibility { occurrence_path: vec![4, 1] };
        let neighbors = [Claim { channel: a.clone(), active: Interval { start: 0., end: 4.25 } }];
        assert!(place(context(&neighbors), recipe(b.clone())).is_ok());
        let overlap = [Claim { channel: a, active: Interval { start: 0., end: 4.25_f64.next_up() } }];
        assert_eq!(place(context(&overlap), recipe(b)), Err(Refusal::ChannelOverlap));
    }
    #[test]
    fn rejects_unproven_duration_and_dependency_or_float_collapse() {
        let mut c = context(&[]);
        c.playhead = 24.;
        assert_eq!(place(c, recipe(Channel::Camera)), Err(Refusal::SpanWouldChangeExistingPlayback));
        let mut c = context(&[]);
        c.playhead = 24.;
        c.can_extend_without_retiming = true;
        assert_eq!(place(c, recipe(Channel::Camera)).unwrap().new_steps, 32);
        let mut c = context(&[]);
        c.dependencies_resolved = false;
        assert_eq!(place(c, recipe(Channel::Camera)), Err(Refusal::TransformDependenciesUnknown));
        let mut staged = recipe(Channel::Camera);
        staged.tracks[0].anchors[1].0 = 0_f64.next_up();
        assert_eq!(place(context(&[]), staged), Err(Refusal::InvalidAnchors));
    }

    #[test]
    fn split_selects_a_single_exact_source_tick_at_fractional_discrete_boundary() {
        let c = ClipPlacement { id: 9, source_id: 2, source_origin: 4.25, source_duration: 9.125, visible: Interval { start: 4.25, end: 13.375 } };
        let at = 7.625;
        let [left, right] = c.split(at, 9, 10).unwrap();
        assert_eq!(left.source_id, right.source_id);
        for tick in [4.25, 5.25, at.next_down(), at, at.next_up(), 13.375_f64.next_down(), 13.375] {
            let from_source = c.playback_tick(tick);
            let resolved = [left.playback_tick(tick), right.playback_tick(tick)];
            assert_eq!(resolved.into_iter().flatten().count(), usize::from(from_source.is_some()));
            assert_eq!(resolved.into_iter().flatten().next().map(f64::to_bits), from_source.map(f64::to_bits));
            let discrete = |t: f64| t >= 3.375;
            assert_eq!(resolved.into_iter().flatten().next().map(discrete), from_source.map(discrete));
        }
        assert_eq!(left.terminal_tick(), right.playback_tick(at));
        assert_eq!(right.terminal_tick(), c.terminal_tick());
        assert_eq!(c.split(c.visible.start, 9, 10), Err(ClipRefusal::OutsideInterior));
        assert_eq!(c.split(c.visible.end, 9, 10), Err(ClipRefusal::OutsideInterior));
        assert_eq!(c.split(at, 10, 10), Err(ClipRefusal::ReusedId));
    }

    #[test]
    fn trim_and_extend_reuse_original_source_without_retime_or_ripple() {
        let c = ClipPlacement { id: 7, source_id: 3, source_origin: 0.5, source_duration: 13.5, visible: Interval { start: 0.5, end: 14.0 } };
        let small = c.trimmed(Interval { start: 4.25, end: 10.125 }).unwrap();
        assert_eq!(small.playback_tick(4.0), None);
        assert_eq!(small.playback_tick(4.25), c.playback_tick(4.25));
        assert_eq!(small.trimmed(c.visible), Ok(c));
        assert_eq!(small.trimmed(Interval { start: 0.4, end: 10.0 }), Err(ClipRefusal::OutsideSource));
    }

    #[test]
    fn uncover_source_then_freeze_last_real_cfr_frame_without_event_refires() {
        let source = ClipPlacement { id: 7, source_id: 3, source_origin: 4.25, source_duration: 7.5, visible: Interval { start: 6., end: 9. } };
        let expanded = source.resized_with_holds(Interval { start: 2., end: 14. }, &[]).unwrap();
        assert_eq!(expanded.playback_sample(2.0), Some(ClipSample::HoldFirst(0.75)));
        assert_eq!(expanded.playback_sample(4.25), Some(ClipSample::Authored(0.0)));
        assert_eq!(expanded.playback_sample(5.5), Some(ClipSample::Authored(1.25)));
        assert_eq!(expanded.playback_sample(11.0), Some(ClipSample::Authored(6.75)));
        assert_eq!(expanded.playback_sample(11.75), Some(ClipSample::HoldLast(6.75)));
        assert_eq!(expanded.playback_sample(13.0), Some(ClipSample::HoldLast(6.75)));
        assert_eq!(expanded.terminal_tick(), Some(6.75));
        assert_eq!(expanded.playback_sample(14.0), None);
        assert_eq!(expanded.event_ticks(Interval { start: 2., end: 4.25 }), None);
        assert_eq!(expanded.event_ticks(Interval { start: 11.75, end: 14. }), None);
        assert_eq!(expanded.event_ticks(Interval { start: 2., end: 14. }), Some(Interval { start: 0., end: 7.5 }));
    }

    #[test]
    fn split_extended_clip_keeps_single_boundary_owner_and_occupied_neighbor_unchanged() {
        let clip = ClipPlacement { id: 11, source_id: 1, source_origin: 4.25, source_duration: 7.5, visible: Interval { start: 4.25, end: 11.75 } };
        let neighbor = Interval { start: 14., end: 20. };
        let grown = clip.resized_with_holds(Interval { start: 2., end: 14. }, &[neighbor]).unwrap();
        assert_eq!(grown.resized_with_holds(Interval { start: 2., end: 14_f64.next_up() }, &[neighbor]), Err(ClipRefusal::Overlap));
        for boundary in [3.0, 7.625, 12.25] {
            let [l, r] = grown.split(boundary, 11, 12).unwrap();
            assert_eq!(l.playback_sample(boundary), None);
            assert_eq!(r.playback_sample(boundary), grown.playback_sample(boundary));
            let all = Interval { start: 2., end: 14. };
            let count = |clip: ClipPlacement, tick: f64| clip.event_ticks(all).is_some_and(|ev| ev.start <= tick && tick < ev.end);
            for tick in [0., 1., boundary - 4.25, 6.75, 7.5] {
                assert_eq!(usize::from(count(l, tick)) + usize::from(count(r, tick)), usize::from(count(grown, tick)));
            }
        }
        let subframe = ClipPlacement { id: 3, source_id: 1, source_origin: 4.25, source_duration: 0.1, visible: Interval { start: 4.25, end: 4.35 } };
        assert_eq!(subframe.resized_with_holds(Interval { start: 4., end: 5. }, &[]), Err(ClipRefusal::NoSourceFrame));
    }

    #[test]
    fn explicit_edit_transaction_keeps_other_tracks_and_refuses_time_or_channel_conflicts() {
        let owner = context(&[]).owner;
        let base = ClipPlacement { id: 11, source_id: 1, source_origin: 4.25, source_duration: 7.5, visible: Interval { start: 4.25, end: 11.75 } };
        let other = ClipPlacement { id: 12, source_id: 2, source_origin: 14., source_duration: 10., visible: Interval { start: 14., end: 24. } };
        let clips = [
            StoredPlacement { clip: base, footprint: vec![Channel::Camera] },
            StoredPlacement { clip: other, footprint: vec![Channel::Camera] },
            StoredPlacement { clip: ClipPlacement { id: 13, ..other }, footprint: vec![Channel::Light { emitter: 4, occurrence_path: vec![6] }] },
        ];
        let stage = |op| stage_edit(owner, owner, &clips, &[], 11, op);
        let moved = stage(EditOperation::Move { new_start: 5.25 }).unwrap();
        assert_eq!(&moved[1..], &clips[1..]);
        assert_eq!(moved[0].clip.playback_sample(6.), clips[0].clip.playback_sample(5.));
        assert_eq!(stage(EditOperation::Move { new_start: 11.25 }), Err(EditRefusal::Conflict));
        assert_eq!(stage(EditOperation::TrimOrHold { visible: Interval { start: 2., end: 14_f64.next_up() } }), Err(EditRefusal::Conflict));
        let split = stage(EditOperation::Cut { at: 7.625, new_right_id: 99 }).unwrap();
        assert_eq!(&split[2..], &clips[1..]);
        assert_eq!(split[0].clip.source_id, split[1].clip.source_id);
        assert_eq!(stage(EditOperation::Cut { at: 7.625, new_right_id: 13 }), Err(EditRefusal::BadStorage));
        assert_eq!(clips[0].clip, base);
    }
}
