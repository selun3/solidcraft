use solidcraft_geom::{Aabb3, Mesh, MeshGeom};
use solidcraft_gpu::wavefront;
use solidcraft_kernel_api::Vec3;
use solidcraft_render::{
    FaceAppearance, ProductMesh, ProductScene,
    job::{CancelToken, ImageRequest, JobId, JobOptions, Phase},
};
use solidcraft_viewport::{Camera, surface::OpaqueSurface};
use std::{
    error::Error,
    fs,
    io::{BufReader, Read},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
type R<T> = Result<T, Box<dyn Error>>;
fn bytes<const N: usize>(r: &mut impl Read) -> R<[u8; N]> {
    let mut b = [0; N];
    r.read_exact(&mut b)?;
    Ok(b)
}
fn count(r: &mut impl Read) -> R<usize> {
    Ok(usize::try_from(u64::from_le_bytes(bytes(r)?))?)
}
fn float(r: &mut impl Read) -> R<f64> {
    Ok(f64::from_le_bytes(bytes(r)?))
}
fn integer(r: &mut impl Read) -> R<u32> {
    Ok(u32::from_le_bytes(bytes(r)?))
}
fn vec(r: &mut impl Read) -> R<Vec3> {
    Ok(Vec3::new(float(r)?, float(r)?, float(r)?))
}
fn vectors(r: &mut impl Read) -> R<Vec<Vec3>> {
    let n = count(r)?;
    (0..n).map(|_| vec(r)).collect()
}
fn surface(r: &mut impl Read) -> R<Option<OpaqueSurface>> {
    if bytes::<1>(r)?[0] == 0 {
        return Ok(None);
    };
    Ok(Some(OpaqueSurface::new(vec(r)?, float(r)?, float(r)?, float(r)?)?))
}
fn load(p: &Path) -> R<ProductScene> {
    let mut r = BufReader::new(fs::File::open(p)?);
    let mut s = ProductScene { meshes: vec![], bounds: Aabb3::EMPTY };
    for _ in 0..count(&mut r)? {
        let n = count(&mut r)?;
        let mut name = vec![0; n];
        r.read_exact(&mut name)?;
        let name = String::from_utf8(name)?;
        let color = bytes(&mut r)?;
        let body_surface = surface(&mut r)?;
        let positions = vectors(&mut r)?;
        let normals = vectors(&mut r)?;
        let triangles = (0..count(&mut r)?).map(|_| Ok([integer(&mut r)?, integer(&mut r)?, integer(&mut r)?])).collect::<R<Vec<_>>>()?;
        let tri_face = (0..count(&mut r)?).map(|_| integer(&mut r)).collect::<R<Vec<_>>>()?;
        let faces = (0..count(&mut r)?)
            .map(|_| Ok(FaceAppearance { face: integer(&mut r)?, color: bytes(&mut r)?, opacity: 1., surface: surface(&mut r)?, transmission: None }))
            .collect::<R<Vec<_>>>()?;
        let mesh = Mesh { positions, normals, triangles, tri_face, ..Default::default() };
        s.bounds = s.bounds.union(&mesh.bounds());
        s.meshes.push(ProductMesh { name, mesh: Arc::new(mesh), color, opacity: 1., surface: body_surface, transmission: None, faces });
    }
    Ok(s)
}
struct RouteLog;
impl log::Log for RouteLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Debug && m.target().starts_with("solidcraft_gpu")
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) && r.args().to_string() == "Penumbra canonical threaded BVH active" {
            eprintln!("PERF_ROUTE,threaded_bvh");
        }
    }
    fn flush(&self) {}
}
static LOGGER: RouteLog = RouteLog;
fn main() -> R<()> {
    log::set_logger(&LOGGER).map_err(|_| "logger registration failed")?;
    log::set_max_level(log::LevelFilter::Debug);
    let a: Vec<_> = std::env::args().collect();
    let mut s = load(Path::new(&a[1]))?;
    let output = Path::new(&a[2]);
    fs::create_dir(output)?;
    let width: u32 = a[3].parse()?;
    let samples: u32 = a[4].parse()?;
    let frames: u32 = a[5].parse()?;
    let mode = &a[6];
    let origin = Vec3::new(a[7].parse()?, a[8].parse()?, a[9].parse()?);
    // Full geometry first; the separately labeled filter only removes triangles
    // which the existing packed-coordinate admission would reject.
    if mode == "filtered" {
        let mut removed = 0usize;
        for b in &mut s.meshes {
            let m = Arc::make_mut(&mut b.mesh);
            let mut keep = Vec::new();
            let mut faces = Vec::new();
            for (i, t) in m.triangles.iter().enumerate() {
                let p = t.map(|j| m.positions[j as usize] - origin).map(|v| [v.x as f32, v.y as f32, v.z as f32]);
                let u = std::array::from_fn::<_, 3, _>(|j| p[1][j] - p[0][j]);
                let v = std::array::from_fn::<_, 3, _>(|j| p[2][j] - p[0][j]);
                let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                if n.iter().map(|x| x * x).sum::<f32>() <= 1e-20 {
                    removed += 1;
                    continue;
                }
                keep.push(*t);
                if let Some(f) = m.tri_face.get(i) {
                    faces.push(*f)
                }
            }
            m.triangles = keep;
            m.tri_face = faces;
        }
        println!("FILTERED_TRIANGLES,{removed}");
    }
    println!("GEOMETRY,{},{}", s.meshes.len(), s.meshes.iter().map(|x| x.mesh.triangles.len()).sum::<usize>());
    // A geometry/PBR witness, not the original authored lighting/optics.
    let r = ImageRequest {
        width,
        height: width * 9 / 16,
        transparent_background: false,
        background: [25, 30, 40],
        camera: Camera { target: origin, yaw: -0.58, pitch: 0.57, distance: 1350., fov: 0.65, ..Default::default() },
        studio_weights: None,
        environment: None,
        textures: None,
        raytrace: None,
        integrator: Default::default(),
    };
    let o = JobOptions { samples, max_depth: 8, seed: 37, linear_exr: true, supersampling: 1, ..Default::default() };
    let host = wavefront::tiled_final_host()?;
    for frame in 0..frames {
        let mut r = r.clone();
        r.camera.yaw += f64::from(frame) * 0.015625;
        let t = Instant::now();
        let prepared = host.prepare_submission(s.clone(), r.clone(), o, None, CancelToken::default())?;
        let admission = prepared.admission();
        let n = admission.triangles;
        let prep = t.elapsed();
        let task = host.submit_prepared(JobId { session: 2601, serial: u64::from(frame) + 1, generation: 1 }, 1, prepared)?;
        let status = task.wait_timeout(Duration::from_secs(150))?;
        if status.progress.phase != Phase::Completed {
            return Err(format!("render failed: {:?}", status.error).into());
        }
        let render = t.elapsed();
        let f = task.frame()?.ok_or("no frame")?;
        fs::write(output.join(format!("frame-{frame:04}.png")), f.png())?;
        fs::write(output.join(format!("frame-{frame:04}.exr")), f.linear_exr().ok_or("no EXR")?)?;
        println!(
            "OPUS_FRAME,{frame},{n},{:.6},{:.6},{:.6}",
            prep.as_secs_f64() * 1000.,
            (render - prep).as_secs_f64() * 1000.,
            t.elapsed().as_secs_f64() * 1000.
        );
    }
    Ok(())
}
