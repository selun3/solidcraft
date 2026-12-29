use super::{Device, device_error, invalid};
use solidcraft_render::{
    job::{CancelToken, ErrorCode, JobError, Result},
    lighting::environment::EnvironmentSource,
};

fn filtered(source: &EnvironmentSource) -> bool {
    cfg!(feature = "experimental-hdr-reconstruction") && source.hdr_source().is_some()
}

pub(super) fn admit(gpu: &Device, source: &EnvironmentSource, textures: bool) -> Result<u64> {
    source.validate()?;
    let info = source.info();
    let bytes = 32 + u64::from(info.width) * u64::from(info.height) * 32;
    if !gpu.supports_hdr_storage(textures) {
        return Err(invalid("Penumbra HDRI needs another native storage binding; this device cannot combine the requested resources"));
    }
    if bytes > gpu.geometry_binding_limit() {
        return Err(JobError::new(ErrorCode::LimitExceeded, "Penumbra HDRI table exceeds the native binding envelope"));
    }
    Ok(source.admitted_bytes())
}

pub(super) fn pack(source: &EnvironmentSource, cancel: &CancelToken) -> Result<Vec<u8>> {
    let source_info = source.info();
    let prepared = source.prepare(cancel)?;
    let [w, h] = prepared.dimensions();
    let (sin, cos) = source_info.rotation_rad.sin_cos();
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(32 + prepared.texels().len() * 32).map_err(|e| JobError::new(ErrorCode::AllocationFailed, e.to_string()))?;
    for v in [w, h, w * h, u32::from(filtered(source))] {
        buffer.extend_from_slice(&v.to_le_bytes());
    }
    for v in [cos as f32, sin as f32, source_info.intensity as f32, 0.0] {
        buffer.extend_from_slice(&v.to_le_bytes());
    }
    for (i, t) in prepared.texels().iter().enumerate() {
        if i % 1024 == 0 {
            cancel.check()?;
        }
        for v in t.rgb.into_iter().chain([t.pdf, t.threshold]) {
            buffer.extend_from_slice(&v.to_le_bytes());
        }
        buffer.extend_from_slice(&t.alias.to_le_bytes());
        buffer.extend_from_slice(&[0; 8]);
    }
    if buffer.is_empty() {
        return Err(device_error("missing HDRI table"));
    }
    Ok(buffer)
}

#[test]
fn hdr_filter_preserves_source_rgb_and_sampling_distribution() -> Result<()> {
    let mut bytes = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 2 +X 4\n".to_vec();
    for i in 0..8 {
        bytes.extend_from_slice(if i == 3 { &[128, 64, 32, 130] } else { &[0; 4] });
    }
    let source = EnvironmentSource::hdr(bytes, 0.0, 1.0, true)?;
    let cancel = CancelToken::default();
    let original = source.prepare(&cancel)?;
    let packed = pack(&source, &cancel)?;
    let read = |offset: usize| f32::from_le_bytes(std::array::from_fn(|k| packed[offset + k]));
    assert_eq!(packed.len(), 32 + 32 * original.texels().len());
    let active = cfg!(feature = "experimental-hdr-reconstruction");
    assert_eq!(packed[12], u8::from(active));
    for (i, t) in original.texels().iter().enumerate() {
        let start = 32 + 32 * i;
        assert_eq!([read(start), read(start + 4), read(start + 8)], t.rgb);
        assert_eq!(read(start + 12), t.pdf);
        assert_eq!(read(start + 16), t.threshold);
        assert_eq!(read(start + 20).to_bits(), t.alias);
        assert_eq!([read(start + 24), read(start + 28)], [0.; 2]);
    }
    Ok(())
}
