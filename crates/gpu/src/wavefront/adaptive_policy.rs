//! Detached CPU policy for a future two-stage adaptive camera dispatch.
//! Pilot samples select final counts and are never included in the exported mean.
//! The caller must implement independently randomized pilot and final streams.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Risk {
    Ordinary,
    Optical,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PolicyError {
    Configuration,
    FilmRegion,
    InputLength,
    PilotCount,
    InvalidSample,
    FinalCount,
    Allocation,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Pilot {
    count: u32,
    mean: [f64; 4],
    m2: [f64; 4],
    risk: Risk,
}

impl Pilot {
    pub(crate) fn new(risk: Risk) -> Self {
        Self {
            count: 0,
            mean: [0.0; 4],
            m2: [0.0; 4],
            risk,
        }
    }

    pub(crate) fn add(&mut self, rgba: [f32; 4]) -> Result<(), PolicyError> {
        if rgba.iter().any(|v| !v.is_finite()) || !(0.0..=1.0).contains(&rgba[3]) {
            return Err(PolicyError::InvalidSample);
        }
        let count = self.count.checked_add(1).ok_or(PolicyError::PilotCount)?;
        for ((mean, m2), value) in self.mean.iter_mut().zip(&mut self.m2).zip(rgba) {
            let value = f64::from(value);
            let delta = value - *mean;
            *mean += delta / f64::from(count);
            *m2 += delta * (value - *mean);
        }
        self.count = count;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Policy {
    pilot: u32,
    minimum_final: u32,
    final_cap: u32,
    optical_floor: u32,
    absolute_rgb: f64,
    relative_rgb: f64,
    coverage: f64,
}

impl Policy {
    /// All RGB and coverage tolerances describe RMS standard error, not a
    /// confidence interval. The optical bound is conditional on the supplied
    /// per-path probability lower bound and independent Bernoulli events.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        pilot: u32,
        minimum_final: u32,
        total_cap: u32,
        absolute_rgb: f64,
        relative_rgb: f64,
        coverage: f64,
        optical_event_probability: f64,
        optical_miss_probability: f64,
    ) -> Result<Self, PolicyError> {
        let final_cap = total_cap
            .checked_sub(pilot)
            .ok_or(PolicyError::Configuration)?;
        let probability = |p: f64| 0.0 < p && p < 1.0;
        if pilot < 2
            || minimum_final == 0
            || minimum_final > final_cap
            || !absolute_rgb.is_finite()
            || absolute_rgb <= 0.0
            || !relative_rgb.is_finite()
            || relative_rgb < 0.0
            || !probability(coverage)
            || !probability(optical_event_probability)
            || !probability(optical_miss_probability)
        {
            return Err(PolicyError::Configuration);
        }
        let floor = optical_miss_probability.ln() / (-optical_event_probability).ln_1p();
        let rounds = |n: f64| n * (-optical_event_probability).ln_1p();
        let n = floor.ceil();
        // Round conservatively if division rounded down across the bound.
        let n = if rounds(n) > optical_miss_probability.ln() {
            n + 1.0
        } else {
            n
        };
        // Do not silently run an optical policy whose stated probability bound
        // is unaffordable. The caller can keep fixed sampling in that case.
        if !n.is_finite() || n > f64::from(final_cap) {
            return Err(PolicyError::Configuration);
        }
        Ok(Self {
            pilot,
            minimum_final,
            final_cap,
            optical_floor: n.max(1.0) as u32,
            absolute_rgb,
            relative_rgb,
            coverage,
        })
    }

    fn count_for(self, pilot: &Pilot, risk: Risk) -> u32 {
        if risk == Risk::Unknown {
            return self.final_cap;
        }
        let min = if risk == Risk::Optical {
            self.minimum_final.max(self.optical_floor)
        } else {
            self.minimum_final
        };
        let mut wanted = f64::from(min);
        for (i, (&mean, &m2)) in pilot.mean.iter().zip(&pilot.m2).enumerate() {
            let tolerance = if i == 3 {
                self.coverage
            } else {
                self.absolute_rgb.max(self.relative_rgb * mean.abs())
            };
            let variance = m2.max(0.0) / f64::from(pilot.count - 1);
            // Dividing the standard deviation avoids squaring tiny inputs.
            let ratio = variance.sqrt() / tolerance;
            wanted = wanted.max(ratio * ratio);
        }
        wanted.ceil().min(f64::from(self.final_cap)) as u32
    }

    /// Summaries are row-major over the core plus its complete one-pixel
    /// neighborhood, clipped only at global image boundaries. No tile-local
    /// clamping is allowed inside the film.
    pub(crate) fn freeze(
        self,
        film: [u32; 2],
        core: Region,
        summaries: &[Pilot],
    ) -> Result<FinalBudget, PolicyError> {
        let Region {
            x,
            y,
            width,
            height,
        } = core;
        let [fw, fh] = film;
        let x_end = x.checked_add(width).ok_or(PolicyError::FilmRegion)?;
        let y_end = y.checked_add(height).ok_or(PolicyError::FilmRegion)?;
        if width == 0 || height == 0 || x_end > fw || y_end > fh {
            return Err(PolicyError::FilmRegion);
        }
        let left = x.saturating_sub(1);
        let top = y.saturating_sub(1);
        let right = x_end.saturating_add(1).min(fw);
        let bottom = y_end.saturating_add(1).min(fh);
        let stride = (right - left) as usize;
        let input_len = stride
            .checked_mul((bottom - top) as usize)
            .ok_or(PolicyError::FilmRegion)?;
        if summaries.len() != input_len {
            return Err(PolicyError::InputLength);
        }
        if summaries.iter().any(|p| p.count != self.pilot) {
            return Err(PolicyError::PilotCount);
        }
        let len = (width as usize)
            .checked_mul(height as usize)
            .ok_or(PolicyError::FilmRegion)?;
        let mut counts = Vec::new();
        counts
            .try_reserve_exact(len)
            .map_err(|_| PolicyError::Allocation)?;
        let at = |gx: u32, gy: u32| &summaries[(gy - top) as usize * stride + (gx - left) as usize];
        for gy in y..y_end {
            for gx in x..x_end {
                let mut risk = Risk::Ordinary;
                for ny in gy.saturating_sub(1)..=gy.saturating_add(1).min(fh - 1) {
                    for nx in gx.saturating_sub(1)..=gx.saturating_add(1).min(fw - 1) {
                        risk = match (risk, at(nx, ny).risk) {
                            (Risk::Unknown, _) | (_, Risk::Unknown) => Risk::Unknown,
                            (Risk::Optical, _) | (_, Risk::Optical) => Risk::Optical,
                            _ => Risk::Ordinary,
                        };
                    }
                }
                counts.push(self.count_for(at(gx, gy), risk));
            }
        }
        Ok(FinalBudget { counts })
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Region {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[derive(Debug)]
pub(crate) struct FinalBudget {
    counts: Vec<u32>,
}

impl FinalBudget {
    pub(crate) fn counts(&self) -> &[u32] {
        &self.counts
    }

    /// Normalize only final signal; incomplete/canceled work is not a final
    /// result. A progressive checkpoint uses a different, actual-count API.
    pub(crate) fn finish(
        &self,
        pixel: usize,
        sum: [f64; 4],
        completed: u32,
    ) -> Result<[f64; 4], PolicyError> {
        if self.counts.get(pixel).copied() != Some(completed) {
            return Err(PolicyError::FinalCount);
        }
        if sum.iter().any(|v| !v.is_finite()) || !(0.0..=f64::from(completed)).contains(&sum[3]) {
            return Err(PolicyError::InvalidSample);
        }
        Ok(sum.map(|value| value / f64::from(completed)))
    }
}
