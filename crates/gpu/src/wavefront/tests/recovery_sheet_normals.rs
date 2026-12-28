use super::*;
use solidcraft_render::{glass_model::GlassModel, transmission::Transmission};

fn sheet(face: bool, normals: Vec<Vec3>) -> ProductScene {
    let mut scene = single([255; 3], Vec3::ZERO);
    let body = &mut scene.meshes[0];
    Arc::make_mut(&mut body.mesh).normals = normals;
    let transmission = Some(Transmission::new(Vec3::ZERO, Some(1.0)).unwrap());
    if face {
        body.faces[0].transmission = transmission;
    } else {
        body.faces.clear();
        body.transmission = transmission;
    }
    scene
}

fn prepare(scene: &ProductScene, check: impl Fn(&[OpticalVolume]) -> Result<()>) -> Result<(Vec<Triangle>, Vec<OpticalVolume>)> {
    let options = serde_json::from_value(serde_json::json!({"samples":8,"max_depth":8})).unwrap();
    let count = scene.meshes[0].mesh.triangle_count();
    prepare_scene_geometry(scene, &recovery_request(), options, Workload::TiledFinal, count, &CancelToken::default(), true, check)
}

#[test]
fn body_and_face_bindings_follow_repaired_corner_order() -> Result<()> {
    let normals = [Vec3::Z, Vec3::new(3., 0., 4.), Vec3::new(0., 3., 4.)];
    for face in [false, true] {
        let mut scene = sheet(face, normals.to_vec());
        let (geometry, _) = prepare(&scene, |_| Ok(()))?;
        let expected = normals.map(|n| vec(UnitVec3::new(n).unwrap().vec()));
        assert_eq!(geometry[0].normals, expected);
        assert!(geometry[0].optics_or_coat[3] < 0.);
        // The far corner loses the short edge in f32. Only a cyclic
        // permutation recovers its winding and the same three corner IDs.
        Arc::make_mut(&mut scene.meshes[0].mesh).positions =
            vec![Vec3::new(100., 100., 0.), Vec3::new(1., 1., 0.), Vec3::new(1. + f64::from(f32::EPSILON), 1., 0.)];
        let (geometry, _) = prepare(&scene, |_| Ok(()))?;
        assert_eq!(geometry[0].normals, [expected[1], expected[2], expected[0]]);
    }
    Ok(())
}

#[test]
fn invalid_or_flat_corners_keep_geometric_fallback() -> Result<()> {
    let tilted = Vec3::new(3., 0., 4.);
    for normals in [
        vec![Vec3::Z; 3],
        vec![tilted; 2],
        vec![tilted, Vec3::ZERO, tilted],
        vec![tilted, -Vec3::Z, tilted],
        vec![tilted, Vec3::X, tilted],
        vec![tilted, Vec3::new(f64::NAN, 0., 1.), tilted],
    ] {
        let (geometry, _) = prepare(&sheet(false, normals), |_| Ok(()))?;
        assert_eq!(geometry[0].normals, [[0.; 3]; 3]);
    }
    Ok(())
}

#[test]
fn rough_boundary_retains_normals_only_after_downgrade() -> Result<()> {
    let mut scene = sheet(false, vec![]);
    let body = &mut scene.meshes[0];
    body.surface = Some(OpaqueSurface::new(Vec3::ZERO, 0., 0.5, 1.5).unwrap());
    body.transmission = Some(Transmission::new(Vec3::ZERO, None).unwrap().with_model(GlassModel { roughness: 0.2, ..Default::default() }).unwrap());
    let mesh = Arc::make_mut(&mut body.mesh);
    mesh.positions = [[-1., -1., -1.], [1., -1., -1.], [1., 1., -1.], [-1., 1., -1.], [-1., -1., 1.], [1., -1., 1.], [1., 1., 1.], [-1., 1., 1.]]
        .map(|[x, y, z]| Vec3::new(x, y, z))
        .to_vec();
    mesh.normals = mesh.positions.clone();
    mesh.triangles =
        vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]];
    mesh.tri_face = vec![0; 12];
    let (certified, glass) = prepare(&scene, |_| Ok(()))?;
    assert_eq!(glass.len(), 1);
    assert!(glass[0].alpha > 0.);
    assert!(certified.iter().all(|t| t.normals == [[0.; 3]; 3]));
    let (downgraded, glass) = prepare(&scene, |g| if g.is_empty() { Ok(()) } else { Err(scene_error("light inside boundary")) })?;
    assert!(glass.is_empty());
    assert_eq!(downgraded.len(), 12);
    assert!(downgraded.iter().all(|t| t.optics_or_coat[3] < 0.
        && t.normals == t.vertices.map(|[x, y, z]| vec(UnitVec3::new(Vec3::new(x.into(), y.into(), z.into())).unwrap().vec()))));
    // A failed certificate instead discards the partial lowering and retries.
    Arc::make_mut(&mut scene.meshes[0].mesh).triangles[11] = [3, 0, 4];
    let (retried, glass) = prepare(&scene, |_| Ok(()))?;
    assert!(glass.is_empty());
    assert_eq!(retried.len(), 12);
    for (a, b) in retried.iter().zip(&downgraded).take(11) {
        assert_eq!(a.normals, b.normals);
        assert_eq!(a.optics_or_coat, b.optics_or_coat);
    }
    Ok(())
}

#[test]
fn split_corners_do_not_smooth_across_a_crease() -> Result<()> {
    let tilted = Vec3::new(0., 3., 4.);
    let mut scene = sheet(false, vec![tilted; 3]);
    let mesh = Arc::make_mut(&mut scene.meshes[0].mesh);
    // Duplicate the shared edge by position, with distinct authored IDs.
    mesh.positions.extend([Vec3::X, Vec3::ZERO, Vec3::Z]);
    mesh.normals.extend([Vec3::Y; 3]);
    mesh.triangles.push([3, 4, 5]);
    mesh.tri_face.push(43);
    let (geometry, _) = prepare(&scene, |_| Ok(()))?;
    assert_eq!(geometry[0].normals, [vec(UnitVec3::new(tilted).unwrap().vec()); 3]);
    assert_eq!(geometry[1].normals, [[0.; 3]; 3]);
    Ok(())
}
