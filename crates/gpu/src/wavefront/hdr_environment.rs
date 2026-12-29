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
    let mut bytes = source.admitted_bytes();
    if filtered(source) {
        // Extra proposal pixels and builder state, including alias scratch.
        bytes += u64::from(info.width) * u64::from(info.height) * 64;
    }
    Ok(bytes)
}

pub(super) fn pack(source: &EnvironmentSource, cancel: &CancelToken) -> Result<Vec<u8>> {
    let source_info = source.info();
    let prepared = source.prepare(cancel)?;
    let [w, h] = prepared.dimensions();
    let (sin, cos) = source_info.rotation_rad.sin_cos();
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(32 + prepared.texels().len() * 32).map_err(|e| JobError::new(ErrorCode::AllocationFailed, e.to_string()))?;
    #[cfg(feature = "experimental-hdr-reconstruction")]
    let reconstruction = filtered(source).then(|| prepared.reconstructed_proposal(cancel)).transpose()?;
    #[cfg(feature = "experimental-hdr-reconstruction")]
    let (distribution, poles) = match &reconstruction {
        Some((proposal, poles)) => (proposal.texels(), *poles),
        None => (prepared.texels(), [[0.0; 3]; 2]),
    };
    #[cfg(not(feature = "experimental-hdr-reconstruction"))]
    let (distribution, poles) = (prepared.texels(), [[0.0_f32; 3]; 2]);
    for v in [w, h, w * h, u32::from(filtered(source))] {
        buffer.extend_from_slice(&v.to_le_bytes());
    }
    for v in [cos as f32, sin as f32, source_info.intensity as f32, 0.0] {
        buffer.extend_from_slice(&v.to_le_bytes());
    }
    for (i, (color, t)) in prepared.texels().iter().zip(distribution).enumerate() {
        if i % 1024 == 0 {
            cancel.check()?;
        }
        for v in color.rgb.into_iter().chain([t.pdf, t.threshold]) {
            buffer.extend_from_slice(&v.to_le_bytes());
        }
        buffer.extend_from_slice(&t.alias.to_le_bytes());
        // The first two records store the north pole. The last two store the south.
        // On a 2x1 map both poles have the same mean.
        let pad = match i {
            0 => [poles[0][0], poles[0][1]],
            1 => [poles[0][2], 0.0],
            n if n + 2 == distribution.len() => [poles[1][0], poles[1][1]],
            n if n + 1 == distribution.len() => [poles[1][2], 0.0],
            _ => [0.0; 2],
        };
        for v in pad {
            buffer.extend_from_slice(&v.to_le_bytes());
        }
    }
    if buffer.is_empty() {
        return Err(device_error("missing HDRI table"));
    }
    Ok(buffer)
}

#[test]
fn hdr_filter_keeps_source_rgb_and_uses_padding_for_poles() -> Result<()> {
    let mut bytes = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 2 +X 4\n".to_vec();
    for i in 0..8 {
        bytes.extend_from_slice(if i == 3 { &[128, 64, 32, 130] } else { &[0; 4] });
    }
    let source = EnvironmentSource::hdr(bytes, 0.0, 1.0, true)?;
    let cancel = CancelToken::default();
    let original = source.prepare(&cancel)?;
    let packed = pack(&source, &cancel)?;
    assert_eq!(packed.len(), 32 + 8 * 32);
    let read = |offset: usize| f32::from_le_bytes(std::array::from_fn(|k| packed[offset + k]));
    let active = cfg!(feature = "experimental-hdr-reconstruction");
    assert_eq!(packed[12], u8::from(active));
    for (i, t) in original.texels().iter().enumerate() {
        let start = 32 + 32 * i;
        assert_eq!([read(start), read(start + 4), read(start + 8)], t.rgb);
        if active {
            assert!(read(start + 12) > 0.0);
        } else {
            assert_eq!(read(start + 12), t.pdf);
            assert_eq!(read(start + 16), t.threshold);
            assert_eq!(read(start + 20).to_bits(), t.alias);
            assert_eq!([read(start + 24), read(start + 28)], [0.; 2]);
        }
    }
    if active {
        assert_eq!([read(56), read(60), read(88)], original.texels()[3].rgb.map(|v| v * 0.25));
        assert_eq!([read(248), read(252), read(280)], [0.; 3]);
    }
    Ok(())
}
