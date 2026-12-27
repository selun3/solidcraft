//! Render an open cylindrical window through the production recovery path.
//! Pass NEW_DIR [--baseline]. The unpatched renderer should ignore smooth normals.
// Fixture trigonometry affects only transient display geometry.
#![allow(clippy::disallowed_methods)]
use solidcraft_geom::{Mesh, MeshGeom};
use solidcraft_gpu::wavefront;
use solidcraft_kernel_api::Vec3;
use solidcraft_render::{
    ProductMesh, ProductScene,
    job::{ImageRequest, JobId, JobOptions, Phase},
    lighting::environment::EnvironmentSource,
    transmission::Transmission,
};
use solidcraft_viewport::{Camera, surface::OpaqueSurface};
use std::{
    error::Error,
    fs,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
enum Normals {
    Missing,
    Smooth,
    Inward,
    Zero,
}

fn window(planar: bool, mode: Normals) -> Result<ProductScene, Box<dyn Error>> {
    let mut mesh = Mesh::default();
    for i in 0..=10u32 {
        let angle = (f64::from(i) - 5.) * 16_f64.to_radians();
        let n = if planar { Vec3::new(0., -1., 0.) } else { Vec3::new(angle.sin(), -angle.cos(), 0.) };
        for z in [-28., 28.] {
            mesh.positions.push(Vec3::new(48. * angle.sin(), 48. * n.y, z));
            match mode {
                Normals::Missing => (),
                Normals::Smooth => mesh.normals.push(n),
                Normals::Inward => mesh.normals.push(-n),
                Normals::Zero => mesh.normals.push(Vec3::ZERO),
            }
        }
        if i > 0 {
            let a = 2 * i - 2;
            mesh.triangles.extend([[a, a + 2, a + 3], [a, a + 3, a + 1]]);
            mesh.tri_face.extend([0, 0]);
        }
    }
    Ok(ProductScene {
        bounds: mesh.bounds(),
        meshes: vec![ProductMesh {
            name: "Open window".into(),
            mesh: Arc::new(mesh),
            color: [255; 3],
            opacity: 1.,
            surface: Some(OpaqueSurface::new(Vec3::ZERO, 0., 0.5, 1.5)?),
            transmission: Some(Transmission::new(Vec3::new(0.06, 0.02, 0.01), Some(2.))?),
            faces: vec![],
        }],
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let out = PathBuf::from(args.next().ok_or("expected NEW_DIR [--baseline]")?);
    let baseline = match args.next() {
        None => false,
        Some(s) if s == "--baseline" && args.next().is_none() => true,
        _ => return Err("expected NEW_DIR [--baseline]".into()),
    };
    fs::create_dir(&out)?;
    // Narrow bright meridians on a dark field reveal jumps at facet joins.
    let mut hdr = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 32 +X 128\n".to_vec();
    for _ in 0..32 {
        for x in 0..128 {
            hdr.extend(if x % 16 < 3 { [160, 160, 160, 132] } else { [128, 128, 128, 124] });
        }
    }
    let environment = Arc::new(EnvironmentSource::hdr(hdr, 0.18, 1., true)?);
    let host = wavefront::automatic_host()?;
    let options = JobOptions { samples: 48, max_depth: 6, seed: 37, linear_exr: true, ..Default::default() };
    let mut serial = 0;
    for (side, yaw) in [("front", 0.), ("back", std::f64::consts::PI)] {
        let request = ImageRequest {
            width: 192,
            height: 128,
            transparent_background: true,
            background: [0; 3],
            camera: Camera { target: Vec3::new(0., -28., 0.), yaw, pitch: 0., distance: 90., fov: 0., ..Default::default() },
            studio_weights: None,
            environment: Some(environment.clone()),
            textures: None,
            raytrace: None,
            integrator: Default::default(),
        };
        let mut capture = |label: &str, planar, mode| -> Result<Vec<u8>, Box<dyn Error>> {
            serial += 1;
            let name = format!("{side}-{label}");
            let scene = window(planar, mode)?;
            let start = Instant::now();
            let job = host.submit_with_options(JobId { session: 281, serial, generation: 1 }, 1, scene, request.clone(), options)?;
            let status = job.wait_timeout(Duration::from_secs(180))?;
            assert_eq!(status.progress.phase, Phase::Completed, "{name}: {status:?}");
            let frame = job.frame()?.ok_or("missing frame")?;
            let exr = frame.linear_exr().ok_or("missing linear master")?;
            fs::write(out.join(format!("{name}.exr")), exr)?;
            fs::write(out.join(format!("{name}.png")), frame.png())?;
            println!("{name} {:.3}s", start.elapsed().as_secs_f64());
            Ok(exr.to_vec())
        };
        let flat = capture("flat", false, Normals::Missing)?;
        let smooth = capture("smooth", false, Normals::Smooth)?;
        assert_eq!(flat == smooth, baseline, "{side}: unexpected smooth response");
        for (label, mode) in [("inward", Normals::Inward), ("zero", Normals::Zero)] {
            assert!(flat == capture(label, false, mode)?, "{side}: {label} fallback changed");
        }
        let planar = capture("plane-flat", true, Normals::Missing)?;
        assert!(planar != flat, "{side}: fixture lacks geometry contrast");
        assert!(planar == capture("plane-smooth", true, Normals::Smooth)?, "{side}: planar response changed");
    }
    Ok(())
}
