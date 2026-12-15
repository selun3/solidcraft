//! Public synthetic native witness: sample ordering, tile boundaries,
//! fresh versus persistent scanline devices, cancellation and recovery.
use solidcraft_geom::{Mesh, MeshGeom};
use solidcraft_gpu::wavefront::{FilmPlan, LinearScanlineSession, render_linear_scanlines};
use solidcraft_kernel_api::Vec3;
use solidcraft_render::{
    ProductMesh, ProductScene,
    job::{CancelToken, ErrorCode, ImageRequest, JobError, JobOptions, linear_exr::ExrScanlineWriter},
};
use solidcraft_render::{
    job::textures::{BaseColorMode, PlanarFrame, RuntimeTextures, TextureBinding, TextureMap},
    texture_input::MapRole,
};
use solidcraft_viewport::Camera;
use std::{error::Error, fs, path::Path, sync::Arc, time::Instant};

type R<T> = Result<T, Box<dyn Error>>;

fn scene(offset: f64, dense: bool) -> ProductScene {
    let mesh = if dense {
        const COLS: u32 = 256;
        const ROWS: u32 = 129;
        let positions = (0..=ROWS)
            .flat_map(|y| {
                (0..=COLS)
                    .map(move |x| Vec3::new(-38. + offset + 75. * f64::from(x) / f64::from(COLS), -27. + 62. * f64::from(y) / f64::from(ROWS), 0.))
            })
            .collect::<Vec<_>>();
        let mut triangles = Vec::new();
        for y in 0..ROWS {
            for x in 0..COLS {
                let a = y * (COLS + 1) + x;
                let b = a + 1;
                let c = a + COLS + 1;
                triangles.extend([[a, b, c], [b, c + 1, c]]);
            }
        }
        assert_eq!(triangles.len(), 66_048);
        Mesh { normals: vec![Vec3::Z; positions.len()], tri_face: vec![0; triangles.len()], positions, triangles, ..Default::default() }
    } else {
        Mesh {
            positions: vec![Vec3::new(-38. + offset, -27., 0.), Vec3::new(37. + offset, -19., 0.), Vec3::new(-5. + offset, 35., 0.)],
            normals: vec![Vec3::Z; 3],
            triangles: vec![[0, 1, 2]],
            tri_face: vec![0],
            ..Default::default()
        }
    };
    ProductScene {
        bounds: mesh.bounds(),
        meshes: vec![ProductMesh {
            name: "Synthetic moving plate".into(),
            mesh: Arc::new(mesh),
            color: [212, 104, 49],
            opacity: 1.0,
            surface: None,
            transmission: None,
            faces: Vec::new(),
        }],
    }
}
fn request() -> ImageRequest {
    ImageRequest {
        width: 87,
        height: 49,
        transparent_background: true,
        background: [30, 40, 50],
        camera: Camera { target: Vec3::ZERO, yaw: 0.23, pitch: 1.2, distance: 83., fov: 0.9, ..Default::default() },
        studio_weights: None,
        environment: None,
        textures: None,
        raytrace: None,
        integrator: Default::default(),
    }
}
fn mapped_texture(red: u8) -> R<Arc<RuntimeTextures>> {
    use image::ImageEncoder;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png).write_image(&[red, 80, 120, 255].repeat(64), 8, 8, image::ExtendedColorType::Rgba8)?;
    Ok(Arc::new(RuntimeTextures::new(vec![TextureBinding {
        body_index: 0,
        body_name: "Synthetic moving plate".into(),
        frame: PlanarFrame { origin: [0.; 3], u: [20., 0., 0.], v: [0., 20., 0.] },
        normal_strength: 1.,
        base_color: Some(TextureMap::new(png, MapRole::BaseColor)?),
        normal: None,
        roughness: None,
        metallic: None,
        base_color_mode: BaseColorMode::Replace,
        flip_v: false,
    }])?))
}
fn render(
    session: Option<&mut LinearScanlineSession>,
    scene: &ProductScene,
    r: &ImageRequest,
    o: JobOptions,
    plan: FilmPlan,
    path: &Path,
) -> R<Vec<u32>> {
    let cancel = CancelToken::default();
    let mut bits = Vec::new();
    let mut row_number = 0;
    let mut writer = ExrScanlineWriter::new(fs::File::create(path)?, r.width, r.height, cancel.clone())?;
    let started = Instant::now();
    let row = |y, pixels: &[[f32; 4]]| {
        assert_eq!(y, row_number);
        assert_eq!(pixels.len(), r.width as usize);
        row_number += 1;
        bits.extend(pixels.iter().flat_map(|p| p.map(f32::to_bits)));
        writer.write_row(y, pixels)
    };
    match session {
        Some(s) => s.render(scene, r, o, plan, &cancel, row)?,
        None => render_linear_scanlines(scene, r, o, plan, &cancel, row)?,
    }
    assert_eq!(row_number, r.height);
    writer.finish()?.sync_all()?;
    println!("sequence_ms {:.6}", started.elapsed().as_secs_f64() * 1000.);
    Ok(bits)
}
fn main() -> R<()> {
    let mut args = std::env::args_os().skip(1);
    let out = args.next().ok_or("usage: penumbra_sequence_qualification NEW_OUTPUT_DIR [dense]")?;
    let dense = match args.next() {
        None => false,
        Some(mode) if mode == "dense" => true,
        _ => return Err("unsupported sequence fixture".into()),
    };
    if args.next().is_some() {
        return Err("too many arguments".into());
    }
    let out = Path::new(&out);
    fs::create_dir(out)?;
    let mut session = LinearScanlineSession::default();
    let mut r = request();
    let mut o = JobOptions { samples: 13, max_depth: 4, seed: 37, linear_exr: true, supersampling: 2, ..Default::default() };
    let plan = FilmPlan::with_tile(r.width, r.height, 2, [31, 17])?;
    let s0 = scene(0., dense);
    let a = render(Some(&mut session), &s0, &r, o, plan, &out.join("resident-first.exr"))?;
    let b = render(None, &s0, &r, o, plan, &out.join("fresh-first.exr"))?;
    assert_eq!(a, b);
    assert_eq!(session.device_opens(), 1);
    let s1 = scene(9., dense);
    r.camera.target = Vec3::new(2., 0., 0.);
    o.seed = 38;
    let c = render(Some(&mut session), &s1, &r, o, plan, &out.join("resident-motion.exr"))?;
    let d = render(None, &s1, &r, o, plan, &out.join("fresh-motion.exr"))?;
    assert_eq!(c, d);
    assert_ne!(a, c, "motion and seed must change the frame");
    assert_eq!(session.device_opens(), 1, "device was not retained across successful jobs");
    let cancel = CancelToken::default();
    let mut rows = 0;
    let err = session
        .render(&s1, &r, o, plan, &cancel, |y, _| {
            assert_eq!(y, 0);
            rows += 1;
            cancel.cancel();
            Ok(())
        })
        .expect_err("cancelled scanline session succeeded");
    assert_eq!(err.code, ErrorCode::Cancelled);
    assert_eq!(rows, 1);
    let recovered = render(Some(&mut session), &s1, &r, o, plan, &out.join("recovered.exr"))?;
    assert_eq!(recovered, d);
    assert_eq!(session.device_opens(), 2);
    let err = session
        .render(&s1, &r, o, plan, &CancelToken::default(), |_, _| Err(JobError::new(ErrorCode::EncodingFailed, "synthetic sink failure")))
        .expect_err("failed sink succeeded");
    assert_eq!(err.code, ErrorCode::EncodingFailed);
    assert_eq!(render(Some(&mut session), &s1, &r, o, plan, &out.join("sink-recovered.exr"))?, d);
    assert_eq!(session.device_opens(), 3);
    let display = solidcraft_render::job::presentation::Presentation {
        exposure_ev: o.exposure_ev,
        tone_map: o.tone_map,
        background: r.background,
        transparent_background: r.transparent_background,
        ..Default::default()
    }
    .display(r.width, r.height)?;
    let linear: Vec<_> = d.as_chunks::<4>().0.iter().map(|p| p.map(f32::from_bits)).collect();
    let mut expected = vec![0; linear.len() * 4];
    display.encode(&linear, &mut expected, &CancelToken::default())?;
    o.linear_exr = false;
    let mut rgba = Vec::new();
    let mut y = 0;
    session.render_rgba8(&s1, &r, o, plan, &CancelToken::default(), |row, bytes| {
        assert_eq!(row, y);
        y += 1;
        rgba.extend_from_slice(bytes);
        Ok(())
    })?;
    assert_eq!(y, r.height);
    assert_eq!(rgba, expected);
    assert_eq!(session.device_opens(), 3);
    fs::write(out.join("direct.rgba"), rgba)?;

    // The same mapped capture twice must issue no second upload. Then
    // change camera-relative atlas origin and texture bytes, comparing
    // against a fresh device with no retained atlas.
    let mut mapped = request();
    mapped.textures = Some(mapped_texture(220)?);
    let mut mapped_options = o;
    mapped_options.samples = 3;
    mapped_options.supersampling = 1;
    let mapped_plan = FilmPlan::with_tile(mapped.width, mapped.height, 1, [31, 17])?;
    let first = render(Some(&mut session), &s0, &mapped, mapped_options, mapped_plan, &out.join("atlas-first.exr"))?;
    let stats_first = session.atlas_stats();
    let geometry_first = session.geometry_stats();
    let layout_first = session.layout_stats();
    assert_eq!(render(Some(&mut session), &s0, &mapped, mapped_options, mapped_plan, &out.join("atlas-repeat.exr"))?, first);
    if let Some(first) = stats_first {
        let repeated = session.atlas_stats().ok_or("atlas stats absent")?;
        assert_eq!(first.full_uploads, 1);
        assert_eq!(repeated.full_uploads, 1);
        assert_eq!(repeated.reused_buffers, 1);
        assert_eq!(first.uploaded_bytes, repeated.uploaded_bytes);
    }
    if let Some(first) = geometry_first {
        let repeat = session.geometry_stats().ok_or("geometry stats absent")?;
        for (before, after) in [(first.triangles, repeat.triangles), (first.bvh, repeat.bvh)] {
            assert_eq!(before.full_uploads, after.full_uploads);
            assert_eq!(before.uploaded_bytes, after.uploaded_bytes);
            assert_eq!(after.reused_buffers, before.reused_buffers + 1);
        }
        println!("geometry exact repeat: zero additional logical upload bytes");
    }
    if let Some(first) = layout_first {
        let repeated = session.layout_stats().ok_or("layout stats absent")?;
        assert_eq!(first.bvh_builds, repeated.bvh_builds);
        assert_eq!(first.layout_hits + 1, repeated.layout_hits);
        assert!(repeated.retained_bytes > 0 && repeated.retained_bytes <= 12 << 20);
        println!("layout exact repeat: zero additional BVH builds; retained bytes={}", repeated.retained_bytes);
    }
    mapped.camera.target = Vec3::new(1., 0., 0.);
    mapped.textures = Some(mapped_texture(40)?);
    let changed = render(Some(&mut session), &s0, &mapped, mapped_options, mapped_plan, &out.join("atlas-changed.exr"))?;
    assert_eq!(render(None, &s0, &mapped, mapped_options, mapped_plan, &out.join("atlas-fresh.exr"))?, changed);
    assert_ne!(first, changed);
    if let Some(first) = stats_first {
        let changed = session.atlas_stats().ok_or("atlas stats absent after change")?;
        assert_eq!(changed.full_uploads, 1);
        assert_eq!(changed.reused_buffers, 2);
        let delta = changed.uploaded_bytes - first.uploaded_bytes;
        assert!(delta > 0 && delta <= first.uploaded_bytes);
        println!("atlas logical bytes full={} delta={}", first.uploaded_bytes, delta);
    }

    if let Some(first) = geometry_first {
        let changed = session.geometry_stats().ok_or("geometry stats absent after change")?;
        assert_eq!(changed.triangles.reused_buffers, first.triangles.reused_buffers + 2);
        assert_eq!(changed.bvh.reused_buffers, first.bvh.reused_buffers + 2);
        let delta = changed.triangles.uploaded_bytes + changed.bvh.uploaded_bytes - first.triangles.uploaded_bytes - first.bvh.uploaded_bytes;
        assert!(delta > 0);
        println!("geometry logical changed bytes={delta}");
    }
    if let Some(layout) = session.layout_stats() {
        println!("layout final builds={} hits={} refits={} bypasses={}", layout.bvh_builds, layout.layout_hits, layout.refits, layout.bypasses);
    }
    let conversions = session.threaded_conversions();
    let enabled = std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_THREADED_BVH").as_deref() == Some(std::ffi::OsStr::new("1"));
    assert_eq!(conversions, if enabled { 5 } else { 0 }, "threaded route activation, not fallback");
    println!("threaded conversions={conversions}");
    println!("qualified: exact scanline outputs, device reuse, geometry/camera/seed change, cancellation, sink failure and recovery");

    Ok(())
}
