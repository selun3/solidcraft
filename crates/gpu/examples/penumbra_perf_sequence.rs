//! Matched scanline sequence benchmark. No private inputs, no desktop installation.
use solidcraft_geom::{Aabb3, Mesh, MeshGeom, Vec3Geom};
use solidcraft_gpu::wavefront::{FilmPlan, LinearScanlineSession};
use solidcraft_kernel_api::Vec3;
use solidcraft_render::{
    ProductMesh, ProductScene,
    job::{CancelToken, ImageRequest, JobOptions, linear_exr::ExrScanlineWriter, presentation::Presentation},
    transmission::Transmission,
};
use solidcraft_viewport::{Camera, surface::OpaqueSurface};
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

fn box_body(name: &str, center: Vec3, half: Vec3, glass: bool) -> R<ProductMesh> {
    let pts = [[-1., -1., -1.], [1., -1., -1.], [1., 1., -1.], [-1., 1., -1.], [-1., -1., 1.], [1., -1., 1.], [1., 1., 1.], [-1., 1., 1.]]
        .map(|[a, b, c]| center + Vec3::new(a * half.x, b * half.y, c * half.z));
    let mut m = Mesh::default();
    for f in [[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]] {
        let [a, b, c] = f.map(|j| pts[j]);
        let n = (b - a).cross(c - a).normalized().ok_or("degenerate box")?;
        let i = m.positions.len() as u32;
        m.positions.extend([a, b, c]);
        m.normals.extend([n; 3]);
        m.triangles.push([i, i + 1, i + 2]);
        m.tri_face.push(0);
    }
    if glass && std::env::var_os("PENUMBRA_SEQUENCE_MESH").is_some() {
        let faces = std::mem::take(&mut m.triangles);
        m.tri_face.clear();
        for [a, b, c] in faces {
            let center = (m.positions[a as usize] + m.positions[b as usize] + m.positions[c as usize]) * (1.0 / 3.0);
            let j = m.positions.len() as u32;
            m.positions.push(center);
            m.normals.push(m.normals[a as usize]);
            m.triangles.extend([[a, b, j], [b, c, j], [c, a, j]]);
            m.tri_face.extend([0; 3]);
        }
        assert_eq!(m.triangles.len(), 36);
    }
    Ok(ProductMesh {
        name: name.into(),
        mesh: Arc::new(m),
        color: [180, 195, 210],
        opacity: 1.,
        surface: Some(OpaqueSurface::new(Vec3::new(0.7, 0.75, 0.8), if glass { 0. } else { 1. }, if glass { 0.5 } else { 0.12 }, 1.5)?),
        transmission: if glass { Some(Transmission::new(Vec3::new(0.025, 0.01, 0.002), None)?) } else { None },
        faces: vec![],
    })
}
fn main() -> R<()> {
    let mut args = std::env::args_os().skip(1);
    let output = args.next().ok_or("usage: penumbra_perf_sequence NEW_OUTPUT_DIR motion|repeat|glass [frames] [width] [samples]")?;
    let kind = args.next().ok_or("missing fixture")?.into_string().map_err(|_| "invalid fixture")?;
    let frames: u32 = args.next().map(|x| x.to_string_lossy().parse()).transpose()?.unwrap_or(8);
    let width: u32 = args.next().map(|x| x.to_string_lossy().parse()).transpose()?.unwrap_or(128);
    let samples: u32 = args.next().map(|x| x.to_string_lossy().parse()).transpose()?.unwrap_or(8);
    if !matches!(kind.as_str(), "motion" | "repeat" | "glass") || frames < 2 || width < 16 || width % 2 != 0 || args.next().is_some() {
        return Err("invalid args".into());
    }
    let out = Path::new(&output);
    fs::create_dir(out)?;
    let mut r = request();
    r.width = width;
    r.height = width * 3 / 4;
    r.height -= r.height % 2;
    r.transparent_background = false;
    let o = JobOptions { samples, max_depth: 8, seed: 37, linear_exr: true, supersampling: 1, ..Default::default() };
    let tile = match std::env::var("PENUMBRA_SEQUENCE_TILE").as_deref() {
        Ok("wide") => [256, 128],
        Ok("large") => [512, 256],
        _ => [128, 96],
    };
    let plan = FilmPlan::with_tile(r.width, r.height, 1, tile)?;
    eprintln!("SEQUENCE_TILE,{:?}", plan.sampled_tile_size());
    let display = Presentation {
        exposure_ev: o.exposure_ev,
        tone_map: o.tone_map,
        background: r.background,
        transparent_background: r.transparent_background,
        ..Default::default()
    }
    .display(r.width, r.height)?;
    let mut session = LinearScanlineSession::default();
    for frame in 0..frames {
        let t = Instant::now();
        let pose = if kind == "repeat" { if frame == 0 { 0. } else { (1 + (frame - 1) / 3) as f64 * 0.125 } } else { f64::from(frame) * 0.125 };
        let mut s = scene(pose, true);
        if kind == "glass" {
            s.meshes.push(box_body("Glass", Vec3::new(-8. + pose, 0., 12.), Vec3::new(9., 10., 10.), true)?);
            s.meshes.push(box_body("Reflective metal", Vec3::new(17., 6., 8.), Vec3::new(7., 8., 6.), false)?);
            s.bounds = s.meshes.iter().fold(Aabb3::EMPTY, |b, m| b.union(&m.mesh.bounds()));
            r.camera.yaw = 0.23 + pose * 0.02;
        }
        let capture = t.elapsed();
        let cancel = CancelToken::default();
        let mut rgba = vec![0u8; (r.width * r.height * 4) as usize];
        let mut writer = ExrScanlineWriter::new(fs::File::create(out.join(format!("frame-{frame:04}.exr")))?, r.width, r.height, cancel.clone())?;
        let mut next = 0;
        session.render(&s, &r, o, plan, &cancel, |y, pixels| {
            assert_eq!(next, y);
            next += 1;
            writer.write_row(y, pixels)?;
            let at = (y * r.width * 4) as usize;
            display.encode_at(pixels, &mut rgba[at..at + (r.width * 4) as usize], &cancel, (y * r.width) as usize)
        })?;
        assert_eq!(next, r.height);
        eprintln!("SEQUENCE_THREADED,{}", session.threaded_conversions());
        writer.finish()?.sync_all()?;
        let before_png = t.elapsed();
        image::save_buffer(out.join(format!("frame-{frame:04}.png")), &rgba, r.width, r.height, image::ColorType::Rgba8)?;
        let wall = t.elapsed();
        let stats = session.layout_stats().unwrap_or_default();
        println!(
            "PERF_FRAME,{frame},{pose},{:.6},{:.6},{:.6},{},{},{},{},{},{}",
            capture.as_secs_f64() * 1000.,
            (wall - before_png).as_secs_f64() * 1000.,
            wall.as_secs_f64() * 1000.,
            stats.bvh_builds,
            stats.layout_hits,
            stats.refits,
            stats.bypasses,
            stats.retained_bytes,
            session.device_opens()
        );
    }
    Ok(())
}
