//! Private-resource-free qualification of the opt-in paired native preview.
//! Run on a chosen device; this is intentionally not an automatic test or export mode.
use serde_json::json;
use solidcraft_geom::{Aabb3, Mesh, MeshGeom};
use solidcraft_gpu::wavefront::{capture_matched_matte_preview, capture_temporal_matte_pair};
use solidcraft_kernel_api::Vec3;
use solidcraft_render::{
    ProductMesh, ProductScene,
    job::{CancelToken, ImageRequest, JobOptions},
};
use std::sync::Arc;

fn plane(name: &str, size: f64, z: f64, center_x: f64, color: [u8; 3]) -> ProductMesh {
    let v = |x, y| Vec3::new(center_x + x, y, z);
    let mesh = Mesh {
        positions: vec![v(-size, -size), v(size, -size), v(size, size), v(-size, size)],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
        tri_face: vec![0, 0],
        ..Mesh::default()
    };
    ProductMesh { name: name.into(), mesh: Arc::new(mesh), color, opacity: 1.0, surface: None, transmission: None, faces: Vec::new() }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let meshes = vec![plane("Matte slate", 12.0, 0.0, 0.0, [180, 161, 133]), plane("Raised occluder", 2.0, 2.5, 1.0, [96, 129, 164])];
    let bounds = meshes.iter().fold(Aabb3::EMPTY, |bounds, mesh| bounds.union(&mesh.mesh.bounds()));
    let scene = ProductScene { meshes, bounds };
    let request = |yaw, pitch| -> Result<ImageRequest, serde_json::Error> {
        serde_json::from_value(json!({
            "width": 64, "height": 56, "transparent_background": true, "background": [0,0,0],
            "camera": {"target": [0,0,0], "yaw": yaw, "pitch": pitch, "distance": 30.0, "fov": 0.65}
        }))
    };
    let current = request(0.10, 0.94)?;
    let previous = request(0.0, 0.98)?;
    let options: JobOptions = serde_json::from_value(json!({
        "samples": 4, "seed": 37, "max_depth": 1,
        "lighting": {"environment": [0.07,0.07,0.07],
            "area_lights": [{"center": [-6,0,9], "u": [4,0,0], "v": [0,-5,0], "radiance": [4.0,3.8,3.6]}]}
    }))?;
    let token = CancelToken::default();
    let pair = capture_temporal_matte_pair(&scene, &current, &previous, options, &token)?;
    let reference = capture_matched_matte_preview(&scene, &current, JobOptions { samples: 32, seed: 136, ..options }, &token)?;
    assert!(pair.accepted > 0);
    assert_eq!(pair.current.master().len(), pair.derivative.len());
    let mut raw_error = 0.0;
    let mut filtered_error = 0.0;
    let mut altered = 0;
    for ((a, b), r) in pair.current.master().iter().zip(&pair.derivative).zip(reference.master()) {
        assert_eq!(a[3].to_bits(), b[3].to_bits());
        if a[3] < 1.0 {
            assert_eq!(a, b);
        }
        if a == b || r[3] != 1.0 {
            continue;
        }
        altered += 1;
        for c in 0..3 {
            let raw_delta = f64::from(a[c]) - f64::from(r[c]);
            raw_error += raw_delta * raw_delta;
            let filtered_delta = f64::from(b[c]) - f64::from(r[c]);
            filtered_error += filtered_delta * filtered_delta;
        }
    }
    assert!(altered > 0, "fixture did not exercise nontrivial accepted history");
    println!(
        "moving matte holdout: accepted={}, altered={altered}, changed-lane linear squared error raw={raw_error:.8}, temporal={filtered_error:.8}",
        pair.accepted
    );
    Ok(())
}
