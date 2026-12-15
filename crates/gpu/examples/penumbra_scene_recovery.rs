//! Native desktop recovery witness. Strict controls remain independent.
use serde_json::json;
use solidcraft_geom::{Aabb3, Mesh, MeshGeom};
use solidcraft_gpu::wavefront;
use solidcraft_kernel_api::Vec3;
use solidcraft_render::{
    ProductMesh, ProductScene,
    job::{CancelToken, ImageHost, ImageRequest, JobId, JobOptions, Phase},
    transmission::Transmission,
};
use solidcraft_viewport::surface::OpaqueSurface;
use std::{error::Error, sync::Arc, time::Duration};

type R<T> = Result<T, Box<dyn Error>>;
fn body(name: &str, positions: Vec<Vec3>, triangles: Vec<[u32; 3]>, glass: bool) -> ProductMesh {
    let count = triangles.len();
    ProductMesh {
        name: name.into(),
        mesh: Arc::new(Mesh { positions, triangles, tri_face: vec![0; count], ..Default::default() }),
        color: [150, 175, 205],
        opacity: 1.0,
        surface: glass.then(|| OpaqueSurface::new(Vec3::ZERO, 0.0, 0.5, 1.5).unwrap()),
        transmission: glass.then(|| Transmission::new(Vec3::new(0.02, 0.01, 0.005), None).unwrap()),
        faces: vec![],
    }
}
fn receiver() -> ProductMesh {
    body(
        "Receiver",
        vec![Vec3::new(-16., -16., -4.), Vec3::new(16., -16., -4.), Vec3::new(16., 16., -4.), Vec3::new(-16., 16., -4.)],
        vec![[0, 1, 2], [0, 2, 3]],
        false,
    )
}
fn cube(name: &str, x: f64) -> ProductMesh {
    let p = [[-4., -4., -2.], [4., -4., -2.], [4., 4., -2.], [-4., 4., -2.], [-4., -4., 2.], [4., -4., 2.], [4., 4., 2.], [-4., 4., 2.]]
        .map(|[a, b, c]| Vec3::new(a + x, b, c));
    body(
        name,
        p.to_vec(),
        vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]],
        true,
    )
}
fn scene(meshes: Vec<ProductMesh>) -> ProductScene {
    let bounds = meshes.iter().fold(Aabb3::EMPTY, |b, m| b.union(&m.mesh.bounds()));
    ProductScene { meshes, bounds }
}
fn render(host: &ImageHost, serial: u64, scene: ProductScene, req: &ImageRequest, opt: JobOptions) -> R<(Vec<u8>, Vec<u8>)> {
    let prepared = host.prepare_submission(scene, req.clone(), opt, None, CancelToken::default())?;
    let task = host.submit_prepared(JobId { session: 8105, serial, generation: 1 }, 1, prepared)?;
    let status = task.wait_timeout(Duration::from_secs(90))?;
    assert_eq!(status.progress.phase, Phase::Completed, "{status:?}");
    let frame = task.frame()?.ok_or("missing frame")?;
    Ok((frame.png().to_vec(), frame.linear_exr().ok_or("missing EXR")?.to_vec()))
}
// The public EXR writer emits uncompressed FLOAT scanlines in ABGR order.
fn center(exr: &[u8], w: usize, h: usize) -> [f32; 3] {
    assert_eq!(&exr[..8], &[118, 47, 49, 1, 2, 0, 0, 0]);
    let cstr_end = |i: usize| i + exr[i..].iter().position(|&b| b == 0).unwrap() + 1;
    let mut n = 8;
    while exr[n] != 0 {
        n = cstr_end(cstr_end(n));
        let size = u32::from_le_bytes(exr[n..n + 4].try_into().unwrap()) as usize;
        n += 4 + size;
    }
    let entry = n + 1 + h / 2 * 8;
    let row = u64::from_le_bytes(exr[entry..entry + 8].try_into().unwrap()) as usize;
    assert_eq!(u32::from_le_bytes(exr[row + 4..row + 8].try_into().unwrap()) as usize, 16 * w);
    [3, 2, 1].map(|i| {
        let p = row + 8 + (i * w + w / 2) * 4;
        f32::from_le_bytes(exr[p..p + 4].try_into().unwrap())
    })
}

fn shadow_witness(host: &ImageHost, serial: &mut u64, scale: u32) -> R<()> {
    // Camera lies between the receiver and sheet: the primary ray never
    // touches glass, whereas each direct-light segment crosses it once.
    let req: ImageRequest = serde_json::from_value(json!({
        "width":32,"height":32,"background":[0,0,0],"transparent_background":false,
        "camera":{"target":[0,0,-4],"yaw":0.0,"pitch":1.5,"distance":2.0,"fov":0.52}
    }))?;
    let opt: JobOptions = serde_json::from_value(json!({
        "samples":4,"seed":37,"max_depth":1,"linear_exr":true,
        "lighting":{"environment":[0,0,0],"directional_lights":[{"direction":[0,0,1],"color":[1,1,1],"intensity":1.0}]}
    }))?;
    let opt = JobOptions { supersampling: scale, ..opt };
    let mut sheet = body(
        "Open colored sheet",
        vec![Vec3::new(-8., -8., 0.), Vec3::new(8., -8., 0.), Vec3::new(8., 8., 0.), Vec3::new(-8., 8., 0.)],
        vec![[0, 1, 2], [0, 2, 3]],
        true,
    );
    sheet.transmission = Some(Transmission::new(Vec3::new(0.5, 0.2, 0.1), Some(2.0))?);
    *serial += 1;
    let (_, clear) = render(host, *serial, scene(vec![receiver()]), &req, opt)?;
    *serial += 1;
    let (_, tinted) = render(host, *serial, scene(vec![receiver(), sheet]), &req, opt)?;
    let clear = center(&clear, 32, 32);
    let tinted = center(&tinted, 32, 32);
    for ((a, b), tau) in clear.into_iter().zip(tinted).zip([1.0_f32, 0.4, 0.2]) {
        assert!(a > 0.0 && b > 0.0, "unexpected black receiver: {a} {b}");
        let expected = (1.0 - 0.04) / (1.0 + 0.04) * (-tau).exp();
        assert!((b / a - expected).abs() < 2e-5, "sheet shadow factor {} != {expected}", b / a);
    }
    println!("scale {scale}: colored sheet shadow matches analytic Fresnel/Beer factor");
    Ok(())
}
fn main() -> R<()> {
    let host = wavefront::automatic_host()?;
    let strict = wavefront::strict_automatic_host()?;
    let req: ImageRequest = serde_json::from_value(json!({
        "width":96,"height":64,"background":[18,20,22],"transparent_background":false,
        "camera":{"target":[0,0,0],"yaw":0.2,"pitch":1.07,"distance":40.0,"fov":0.62}
    }))?;
    let opt: JobOptions = serde_json::from_value(json!({
        "samples":8,"seed":37,"max_depth":8,"linear_exr":true,
        "lighting":{"environment":[0.18,0.21,0.24],"area_lights":[{"center":[-15,-8,15],"u":[0,5,0],"v":[0,0,6],"radiance":[3.0,2.9,2.7]}]}
    }))?;
    let clean = scene(vec![receiver()]);
    let mut dirty = clean.clone();
    {
        let mesh = Arc::make_mut(&mut dirty.meshes[0].mesh);
        mesh.triangles.extend([[0, 0, 1], [0, 1, 999]]);
        mesh.tri_face.extend([0, 0]);
    }
    let crossed = scene(vec![receiver(), cube("Crossing glass A", -2.0), cube("Crossing glass B", 2.0)]);
    let mut empty = scene(vec![receiver()]);
    {
        let mesh = Arc::make_mut(&mut empty.meshes[0].mesh);
        mesh.triangles = vec![[0, 0, 0]];
        mesh.tri_face = vec![0];
    }
    let mut serial = 0;
    for scale in [1, 2] {
        let options = JobOptions { supersampling: scale, ..opt };
        assert!(strict.prepare_submission(dirty.clone(), req.clone(), options, None, CancelToken::default()).is_err());
        assert!(strict.prepare_submission(crossed.clone(), req.clone(), options, None, CancelToken::default()).is_err());
        serial += 1;
        let baseline = render(&strict, serial, clean.clone(), &req, options)?;
        serial += 1;
        let good = render(&host, serial, clean.clone(), &req, options)?;
        serial += 1;
        let bad = render(&host, serial, dirty.clone(), &req, options)?;
        assert!(baseline == good, "clean path changed at scale {scale}");
        assert!(good == bad, "invalid primitive changed the good film at scale {scale}");
        serial += 1;
        let optical = render(&host, serial, crossed.clone(), &req, options)?;
        assert!(good != optical, "crossed glass missing from film at scale {scale}");
        serial += 1;
        let background = render(&host, serial, empty.clone(), &req, options)?;
        assert!(background != good, "empty geometry did not yield a separate film");
        println!("scale {scale}: strict refusal, exact clean/dirty PNG+EXR, crossed glass, empty film passed");
        shadow_witness(&host, &mut serial, scale)?;
    }
    Ok(())
}
