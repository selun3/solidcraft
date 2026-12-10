//! Validates authored linear radiance against actual captured opaque occurrences.
use super::{Result, invalid};
use solidcraft_render::{
    ProductScene,
    job::{EmissionSides, ImageRequest},
};

pub(super) const CAP: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Packed {
    pub rgb: [f32; 3],
    // Positive: geometric front. Negative: both sides. Zero is unbound.
    pub signed_occurrence: f32,
}

pub(super) fn resolve(scene: &ProductScene, request: &ImageRequest) -> Result<Vec<Packed>> {
    let Some(rt) = request.raytrace.as_ref() else {
        return Ok(Vec::new());
    };
    if !rt.surface_emissions_only() {
        return Err(invalid("Penumbra accepts only surface emission from the CPU raytrace options"));
    }
    rt.validate()?;
    let emitters = rt.emissions.as_deref().unwrap_or_default();
    let mut result = Vec::with_capacity(emitters.len());
    for e in emitters {
        let body = scene.meshes.get(e.body_index).ok_or_else(|| invalid("surface emission has no captured occurrence"))?;
        if body.name != e.body {
            return Err(invalid("surface emission body index and name disagree"));
        }
        if body.opacity != 1.0 || body.transmission.is_some() || body.faces.iter().any(|f| f.opacity != 1.0 || f.transmission.is_some()) {
            return Err(invalid("authored surface emission requires an opaque occurrence without transmissive faces"));
        }
        let ordinal = e.body_index + 1;
        if ordinal > 1 << 24 {
            return Err(invalid("surface emission occurrence cannot be represented exactly"));
        }
        let sign = if e.sides == EmissionSides::Both { -1.0 } else { 1.0 };
        result.push(Packed { rgb: e.color.map(|c| (c * e.strength) as f32), signed_occurrence: sign * ordinal as f32 });
    }
    Ok(result)
}
