//! Proposal for the continuous GPU environment. Original RGB stays on the source.
use super::{CancelToken, PI, PreparedEnvironment, Result, invalid, reserve, row_solid_angle};

impl PreparedEnvironment {
    /// Integrate the linear segments over each cell in azimuth and z.
    /// The two polar row averages are the longitude-independent pole values.
    pub fn reconstructed_proposal(&self, cancel: &CancelToken) -> Result<(Self, [[f32; 3]; 2])> {
        cancel.check()?;
        let w = self.width as usize;
        let h = self.height as usize;
        let mut pixels = reserve(self.texels.len())?;
        let pole = |row: usize| {
            let mut sum = [0.0; 3];
            for t in &self.texels[row * w..(row + 1) * w] {
                for (s, v) in sum.iter_mut().zip(t.rgb) {
                    *s += f64::from(v);
                }
            }
            sum.map(|v| v / w as f64)
        };
        let poles = [pole(0), pole(h - 1)];
        let area = |j| row_solid_angle(self.width, self.height, j);
        // Keep a small uniform component for quantized polar directions and dark cells.
        let average = self.luminance_integral / (4.0 * PI);
        for j in 0..h {
            let north = j.saturating_sub(1);
            let south = (j + 1).min(h - 1);
            // Each edge has a symmetric transition of half-width min(dz)/2.
            // Integrating the neighboring contribution on this side gives min(dz)/8.
            let weight = |k| if j == k { 0.25 } else { 0.125 * (area(k) / area(j)).min(1.0) };
            let (n, s) = (weight(north), weight(south));
            for i in 0..w {
                if i % 1024 == 0 {
                    cancel.check()?;
                }
                let row = |r: usize| {
                    let rgb = |x: usize| self.texels[r * w + x].rgb.map(f64::from);
                    let left = rgb((i + w - 1) % w);
                    let center = rgb(i);
                    let right = rgb((i + 1) % w);
                    std::array::from_fn::<_, 3, _>(|k| 0.75 * center[k] + 0.125 * (left[k] + right[k]))
                };
                let a = if north == j { poles[0] } else { row(north) };
                let b = row(j);
                let c = if south == j { poles[1] } else { row(south) };
                pixels.push(std::array::from_fn(|k| {
                    let v = a[k] * n + b[k] * (1.0 - n - s) + c[k] * s;
                    (v + (average - v) / 65536.0) as f32
                }));
            }
        }
        let proposal = Self::new(self.width, self.height, pixels, cancel)?;
        if proposal.texels.iter().any(|t| !t.pdf.is_normal() || t.pdf <= 0.0) {
            return Err(invalid("filtered environment requires full sampling support"));
        }
        Ok((proposal, poles.map(|rgb| rgb.map(|v| v as f32))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hdr_filter_conserves_spherical_mass_and_covers_dark_neighbors() {
        let cancel = CancelToken::default();
        for h in [1u32, 2, 3, 8] {
            let w = h * 2;
            for row in 0..h {
                let mut pixels = vec![[0.0; 3]; (w * h) as usize];
                let idx = ((row + 1) * w - 1) as usize;
                pixels[idx] = [12., 4., 1.];
                let src = PreparedEnvironment::new(w, h, pixels, &cancel).unwrap();
                let (table, poles) = src.reconstructed_proposal(&cancel).unwrap();
                assert!((table.luminance_integral() / src.luminance_integral() - 1.).abs() < 1e-6);
                let mut integral = 0.;
                for (i, t) in table.texels().iter().enumerate() {
                    assert!(t.pdf > 0. && t.pdf.is_normal());
                    integral += f64::from(t.pdf) * row_solid_angle(w, h, i / w as usize);
                }
                assert!((integral - 1.).abs() < 1e-6);
                assert!(table.texels()[(row * w) as usize].pdf > table.texels()[idx].pdf * 0.1);
                for (k, y) in [0, h - 1].into_iter().enumerate() {
                    assert_eq!(poles[k][0], if y == row { 12. / w as f32 } else { 0. });
                }
            }
        }
    }

    #[test]
    fn hdr_filter_constant_furnace_and_cancellation() {
        let cancel = CancelToken::default();
        for value in [0., 1., 1e6] {
            let src = PreparedEnvironment::new(8, 4, vec![[value; 3]; 32], &cancel).unwrap();
            let (proposal, poles) = src.reconstructed_proposal(&cancel).unwrap();
            assert_eq!(poles, [[value; 3]; 2]);
            for t in proposal.texels() {
                assert_eq!(t.rgb, [value; 3]);
                assert!((f64::from(t.pdf) * 4. * PI - 1.).abs() < 1e-6);
            }
            let stopped = CancelToken::default();
            stopped.cancel();
            assert!(src.reconstructed_proposal(&stopped).is_err());
        }
    }
}
