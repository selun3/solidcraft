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
    }
    Ok(())
}
