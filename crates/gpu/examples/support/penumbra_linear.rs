//! Read the internal uncompressed ABGR f32 scanline fixture output.
pub(super) fn mean_rgb(exr: &[u8], w: usize, h: usize) -> [f64; 3] {
    assert_eq!(&exr[..8], &[118, 47, 49, 1, 2, 0, 0, 0]);
    let cstr_end = |i: usize| i + exr[i..].iter().position(|&b| b == 0).unwrap() + 1;
    let mut n = 8;
    while exr[n] != 0 {
        n = cstr_end(cstr_end(n));
        n += 4 + u32::from_le_bytes(exr[n..n + 4].try_into().unwrap()) as usize;
    }
    let mut rgb = [0.0; 3];
    for y in 0..h {
        let entry = n + 1 + y * 8;
        let row = u64::from_le_bytes(exr[entry..entry + 8].try_into().unwrap()) as usize;
        assert_eq!(u32::from_le_bytes(exr[row + 4..row + 8].try_into().unwrap()) as usize, 16 * w);
        for (c, plane) in [3, 2, 1].into_iter().enumerate() {
            for x in 0..w {
                let p = row + 8 + (plane * w + x) * 4;
                rgb[c] += f64::from(f32::from_le_bytes(exr[p..p + 4].try_into().unwrap()));
            }
        }
    }
    rgb.map(|v| v / (w * h) as f64)
}
