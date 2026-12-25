//! Read-only properties of the actual selected movement keys, independent of
//! the active track and the representatives drawn in a zoomed-out lane.
use super::MovementKey;
use crate::SolveApp;
use solidcraft_engine::doc::motion::{StudyEasing, StudyKey};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Outgoing<'a> {
    Last,
    Formula(&'a str),
    Preset(StudyEasing),
}

#[derive(Debug, PartialEq)]
struct Summary<'a> {
    // None means mixed. A terminal key has no outgoing segment, not a linear one.
    angle: Option<bool>,
    value: Option<f64>,
    outgoing: Option<Outgoing<'a>>,
}

fn summary<'a>(tracks: &'a [StudyKey], keys: &[MovementKey], angle: impl Fn(u64, usize) -> Option<bool>) -> Option<Summary<'a>> {
    if keys.len() < 2 {
        return None;
    }
    let tracks: BTreeMap<_, _> = tracks.iter().map(|t| ((t.joint, t.index), t)).collect();
    let mut units = BTreeMap::new();
    let mut result: Option<Summary<'a>> = None;
    for key in keys {
        let track = *tracks.get(&key.track())?;
        let i = track.points.binary_search_by(|(step, _)| step.total_cmp(&key.step)).ok()?;
        let value = track.points[i].1;
        let angular = (*units.entry(key.track()).or_insert_with(|| angle(key.joint, key.dof)))?;
        let outgoing = if i + 1 == track.points.len() {
            Outgoing::Last
        } else if let Some(expr) = track.curve(i) {
            Outgoing::Formula(expr)
        } else {
            Outgoing::Preset(track.easing(i))
        };
        if let Some(s) = &mut result {
            if s.angle != Some(angular) {
                s.angle = None;
            }
            if s.angle.is_none() || s.value != Some(value) {
                s.value = None;
            }
            if s.outgoing != Some(outgoing) {
                s.outgoing = None;
            }
        } else {
            result = Some(Summary { angle: Some(angular), value: Some(value), outgoing: Some(outgoing) });
        }
    }
    result
}

pub(super) fn show(app: &SolveApp, ui: &mut egui::Ui, tracks: &[StudyKey], keys: &[MovementKey]) {
    let Some(s) = summary(tracks, keys, |joint, index| {
        let kind = app.session.doc.joint(joint)?.kind;
        kind.dofs().get(index).map(|_| kind.is_angle(index))
    }) else {
        return;
    };
    let mixed = tr!(app, "animation.selection.mixed");
    let unit = match s.angle {
        Some(true) => "°",
        Some(false) => "mm",
        None => "° / mm",
    };
    let value = match s.value {
        Some(v) => format!("{:.3}", if s.angle == Some(true) { v.to_degrees() } else { v }),
        None => mixed.to_string(),
    };
    let outgoing = match s.outgoing {
        None => mixed,
        Some(Outgoing::Last) => tr!(app, "None"),
        Some(Outgoing::Formula(expr)) => expr,
        Some(Outgoing::Preset(easing)) => match easing {
            StudyEasing::Linear => tr!(app, "animation.easing.linear"),
            StudyEasing::EaseIn => tr!(app, "animation.easing.in"),
            StudyEasing::EaseOut => tr!(app, "animation.easing.out"),
            StudyEasing::EaseInOut => tr!(app, "animation.easing.in_out"),
            StudyEasing::Step => tr!(app, "animation.easing.step"),
        },
    };
    for (field, title, text, diverse) in [
        ("value", tr!(app, "Value"), value.as_str(), s.value.is_none()),
        ("units", tr!(app, "ui.units"), unit, s.angle.is_none()),
        ("outgoing", tr!(app, "animation.easing.outgoing"), outgoing, s.outgoing.is_none()),
    ] {
        let response = ui.add(egui::Label::new(format!("{title} · {text}")).wrap());
        let kind = if diverse { "mixed" } else { "common" };
        crate::scenario::publish_target(&format!("animation:selection:{field}:{kind}"), response.rect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn track(index: usize) -> StudyKey {
        StudyKey {
            animation_muted: false,
            joint: 1,
            index,
            points: vec![(0., 0.), (1., 0.), (2., 2.)],
            exprs: vec![],
            easings: vec![],
            curves: vec![],
        }
    }
    fn key(dof: usize, step: f64) -> MovementKey {
        MovementKey { joint: 1, dof, step }
    }
    fn angle(_: u64, index: usize) -> Option<bool> {
        Some(index == 0)
    }
    #[test]
    fn compares_values_before_rounding_and_never_merges_degrees_with_mm() {
        let mut tracks = [track(0), track(1)];
        let same = [key(0, 0.), key(0, 1.)];
        assert_eq!(
            summary(&tracks, &same, angle),
            Some(Summary { angle: Some(true), value: Some(0.), outgoing: Some(Outgoing::Preset(StudyEasing::Linear)) })
        );
        tracks[0].points[1].1 = 1e-10;
        let split = summary(&tracks, &same, angle).unwrap();
        assert_eq!((split.angle, split.value), (Some(true), None));
        let mixed = summary(&tracks, &[key(1, 0.), key(0, 0.), key(1, 1.)], angle).unwrap();
        assert_eq!((mixed.angle, mixed.value), (None, None));
        assert_eq!(mixed.outgoing, Some(Outgoing::Preset(StudyEasing::Linear)));
    }
    #[test]
    fn distinguishes_endpoints_formulas_and_presets_without_mutating_the_tracks() {
        let mut tracks = [track(0), track(1)];
        tracks[0].curves = vec![Some("t".into()), Some("t".into())];
        tracks[1].easings = vec![StudyEasing::EaseIn, StudyEasing::Step];
        let before = tracks.clone();
        let outgoing = |a, b| summary(&tracks, &[a, b], angle).unwrap().outgoing;
        assert_eq!(outgoing(key(0, 0.), key(0, 1.)), Some(Outgoing::Formula("t")));
        assert_eq!(outgoing(key(0, 2.), key(1, 2.)), Some(Outgoing::Last));
        assert_eq!(outgoing(key(1, 0.), key(1, 1.)), None);
        assert_eq!(outgoing(key(0, 0.), key(1, 0.)), None);
        assert_eq!(outgoing(key(0, 0.), key(0, 2.)), None);
        assert_eq!(tracks, before);
        tracks[0].curves[1] = Some("1-t".into());
        assert_eq!(summary(&tracks, &[key(0, 0.), key(0, 1.)], angle).unwrap().outgoing, None);
    }
    #[test]
    fn skips_single_or_stale_selections_instead_of_showing_partial_results() {
        let tracks = [track(0)];
        assert!(summary(&tracks, &[key(0, 0.)], angle).is_none());
        assert!(summary(&tracks, &[key(0, 0.), key(1, 1.)], angle).is_none());
        assert!(summary(&tracks, &[key(0, 0.), key(0, 0.5)], angle).is_none());
        assert!(summary(&tracks, &[key(0, 0.), key(0, 1.)], |_, _| None).is_none());
    }
}
