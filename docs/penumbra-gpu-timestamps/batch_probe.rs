use solidcraft_geom::{Aabb3, Mesh, MeshGeom, Vec3Geom};
use solidcraft_gpu::wavefront;
use solidcraft_kernel_api::Vec3;
use solidcraft_render::{
    ProductMesh, ProductScene,
    job::{CancelToken, ImageRequest, JobId, JobOptions, Phase},
    transmission::Transmission,
};
use solidcraft_viewport::{Camera, surface::OpaqueSurface};
use std::{
    error::Error,
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
type R<T> = Result<T, Box<dyn Error>>;
fn box_body(name: &str, center: Vec3, half: Vec3, glass: bool) -> R<ProductMesh> {
    let pts = [
        [-1., -1., -1.],
        [1., -1., -1.],
        [1., 1., -1.],
        [-1., 1., -1.],
        [-1., -1., 1.],
        [1., -1., 1.],
        [1., 1., 1.],
        [-1., 1., 1.],
    ]
    .map(|[a, b, c]| center + Vec3::new(a * half.x, b * half.y, c * half.z));
    let mut m = Mesh::default();
    for f in [
        [0, 2, 1],
        [0, 3, 2],
        [4, 5, 6],
        [4, 6, 7],
        [0, 1, 5],
        [0, 5, 4],
        [1, 2, 6],
        [1, 6, 5],
        [2, 3, 7],
        [2, 7, 6],
        [3, 0, 4],
        [3, 4, 7],
    ] {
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
            let center =
                (m.positions[a as usize] + m.positions[b as usize] + m.positions[c as usize])
                    * (1.0 / 3.0);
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
        surface: Some(OpaqueSurface::new(
            Vec3::new(0.7, 0.75, 0.8),
            if glass { 0. } else { 1. },
            if glass { 0.5 } else { 0.12 },
            1.5,
        )?),
        transmission: if glass {
            Some(Transmission::new(Vec3::new(0.025, 0.01, 0.002), None)?)
        } else {
            None
        },
        faces: vec![],
    })
}

fn fixture(glass: bool) -> R<ProductScene> {
    let mut meshes = Vec::new();
    let mut base = box_body(
        "Base",
        Vec3::new(0., 0., -2.),
        Vec3::new(72., 32., 1.),
        false,
    )?;
    base.surface = None;
    base.color = [65, 85, 110];
    meshes.push(base);
    for i in -4..=4 {
        let mut stripe = box_body(
            &format!("Stripe {i}"),
            Vec3::new(f64::from(i) * 9., 0., 0.),
            Vec3::new(3.5, 23., 0.75),
            false,
        )?;
        if i % 2 == 0 {
            stripe.surface = None;
            stripe.color = [215, 110, 45];
        }
        meshes.push(stripe);
    }
    if glass {
        for i in 0..2 {
            meshes.push(box_body(
                &format!("Glass pane {i}"),
                Vec3::new(f64::from(i) * 8. - 4., 0., 4. + f64::from(i) * 5.),
                Vec3::new(30., 16., 1.5),
                true,
            )?);
        }
    }
    let bounds = meshes
        .iter()
        .fold(Aabb3::EMPTY, |b, m| b.union(&m.mesh.bounds()));
    Ok(ProductScene { bounds, meshes })
}
fn main() -> R<()> {
    let out = std::env::args_os().nth(1).ok_or("missing output dir")?;
    let dir = Path::new(&out);
    fs::create_dir(dir)?;
    let open = Instant::now();
    let host = wavefront::tiled_final_host()?;
    println!("open,{}", open.elapsed().as_secs_f64());
    let schedule = std::env::var("PENUMBRA_PIPELINE_PROBE").ok();
    let (width, height, samples, groups, views) = match schedule.as_deref() {
        None => (1920, 540, 8, 2, 2),
        Some("alternating") => (320, 180, 2, 12, 1),
        Some("grouped") => (320, 180, 2, 2, 6),
        Some(_) => return Err("unknown pipeline probe schedule".into()),
    };
    let options = JobOptions {
        samples,
        max_depth: 8,
        seed: 37,
        linear_exr: true,
        supersampling: 1,
        ..Default::default()
    };
    for k in 0usize..groups {
        let kind = ["opaque", "glass"][k % 2];
        let capture = Instant::now();
        let scene = fixture(k % 2 == 1)?;
        // Glass and opaque materials normally share one shader. Select a
        // real second WGSL variant independently of traversal specialization.
        let mut options = options;
        if schedule.is_some() && kind == "opaque" {
            options.aging.push(solidcraft_render::job::aging::AgingLayer::default())?;
            assert!(options.aging.active());
            eprintln!("PROBE_VARIANT,aged_opaque");
        }
        println!("capture,{kind},{}", capture.elapsed().as_secs_f64());
        for view in 0u32..views {
            let n = (k / 2) as u32 * views + view;
            let now = Instant::now();
            let req = ImageRequest {
                width,
                height,
                transparent_background: false,
                background: [30, 40, 50],
                camera: Camera {
                    target: Vec3::ZERO,
                    yaw: 0.23 + 0.07 * f64::from(n),
                    pitch: 1.23,
                    distance: 85.,
                    fov: 0.75,
                    ..Default::default()
                },
                studio_weights: None,
                environment: None,
                textures: None,
                raytrace: None,
                integrator: Default::default(),
            };
            let p =
                host.prepare_submission(scene.clone(), req, options, None, CancelToken::default())?;
            let a = p.admission();
            let mem = a.estimated_total_bytes;
            let prep = now.elapsed().as_secs_f64();
            let serial = k as u64 * u64::from(views) + u64::from(view) + 1;
            let j = host.submit_prepared(
                JobId {
                    session: 2900,
                    serial,
                    generation: 1,
                },
                1,
                p,
            )?;
            let status = j.wait_timeout(Duration::from_secs(60))?;
            assert_eq!(status.progress.phase, Phase::Completed, "{status:?}");
            let frame = j.frame()?.ok_or("missing frame")?;
            assert_eq!(frame.info.executor.as_str(), wavefront::EXECUTOR_ID);
            assert_eq!((frame.info.width, frame.info.height), (width, height));
            let wall = now.elapsed().as_secs_f64();
            fs::write(dir.join(format!("{kind}-{n}.png")), frame.png())?;
            fs::write(
                dir.join(format!("{kind}-{n}.exr")),
                frame.linear_exr().ok_or("missing EXR")?,
            )?;
            println!(
                "frame,{serial},{kind},{n},{prep},{wall},{mem},{}",
                frame.info.executor.as_str()
            );
        }
    }
    assert!(host.close(Duration::from_secs(5)));
    Ok(())
}
