//! Native desktop recovery witness. Strict controls remain independent.
use cad_geom::det::DetMath;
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
        let expected = (1.0 - 0.04) / (1.0 + 0.04) * (-tau).det_exp();
        assert!((b / a - expected).abs() < 2e-5, "sheet shadow factor {} != {expected}", b / a);
    }
    println!("scale {scale}: colored sheet shadow matches analytic Fresnel/Beer factor");
    Ok(())
}
fn nested_witness(host: &ImageHost, strict: &ImageHost, serial: &mut u64, scale: u32) -> R<()> {
    let req: ImageRequest = serde_json::from_value(json!({
        "width":32,"height":32,"background":[0,0,0],"transparent_background":false,
        "camera":{"target":[0,0,0],"yaw":0.0,"pitch":std::f64::consts::FRAC_PI_2,"distance":40.0,"fov":0.05}
    }))?;
    let opt: JobOptions = serde_json::from_value(json!({
        "samples":8,"seed":37,"max_depth":8,"linear_exr":true,
        "lighting":{"environment":[1,1,1]}
    }))?;
    let opt = JobOptions { supersampling: scale, ..opt };
    let mut outer = cube("Outer medium", 0.0);
    for p in &mut Arc::make_mut(&mut outer.mesh).positions {
        *p = *p * 2.0;
    }
    let mut inner = cube("Inner medium", 0.0);
    let tau_outer = [0.03_f64, 0.02, 0.01];
    let tau_inner = [0.08_f64, 0.04, 0.02];
    outer.surface = Some(OpaqueSurface::new(Vec3::ZERO, 0.0, 0.5, 1.0)?);
    inner.surface = outer.surface;
    outer.transmission = Some(Transmission::new(Vec3::new(tau_outer[0], tau_outer[1], tau_outer[2]), None)?);
    inner.transmission = Some(Transmission::new(Vec3::new(tau_inner[0], tau_inner[1], tau_inner[2]), None)?);
    let nested = scene(vec![outer.clone(), inner.clone()]);
    assert!(strict.prepare_submission(nested.clone(), req.clone(), opt, None, CancelToken::default()).is_err());
    *serial += 1;
    let (_, only_outer) = render(host, *serial, scene(vec![outer]), &req, opt)?;
    *serial += 1;
    let (_, both) = render(host, *serial, nested, &req, opt)?;
    let (a, b) = (center(&only_outer, 32, 32), center(&both, 32, 32));
    for k in 0..3 {
        let expected_outer = (-8.0 * tau_outer[k]).det_exp() as f32;
        let expected_nested = (-4.0 * (tau_outer[k] + tau_inner[k])).det_exp() as f32;
        assert!((a[k] - expected_outer).abs() < 2e-4, "outer channel {}: {} != {}", k, a[k], expected_outer);
        assert!((b[k] - expected_nested).abs() < 2e-4, "nested channel {}: {} != {}", k, b[k], expected_nested);
    }
    println!("scale {scale}: nested medium Beer chord matches analytic reference");
    Ok(())
}

// Independent parallel-layer path enumeration: Snell's conserved
// tangential optical momentum gives the oblique chord and both Fresnel
// polarizations. Recursion accounts for repeated internal reflections.
fn layered_reference(indices: [f64; 5], extinction: [f64; 5], momentum: f64, layer: usize, direction: i32, depth: u32) -> f64 {
    if (layer == 0 && direction < 0) || (layer == 4 && direction > 0) {
        return 1.0;
    }
    if depth == 0 {
        return 0.0;
    }
    let next = (layer as i32 + direction) as usize;
    let ni = indices[layer];
    let nt = indices[next];
    let ci = (1.0 - (momentum / ni).det_powi(2)).sqrt();
    let distance = [0.0, 2.0, 4.0, 2.0, 0.0][layer] / ci;
    let attenuation = (-distance * extinction[layer]).det_exp();
    if momentum >= nt {
        return attenuation * layered_reference(indices, extinction, momentum, layer, -direction, depth - 1);
    }
    let ct = (1.0 - (momentum / nt).det_powi(2)).sqrt();
    let rs = (ni * ci - nt * ct) / (ni * ci + nt * ct);
    let rp = (nt * ci - ni * ct) / (nt * ci + ni * ct);
    let reflectance = 0.5 * (rs * rs + rp * rp);
    attenuation
        * (reflectance * layered_reference(indices, extinction, momentum, layer, -direction, depth - 1)
            + (1.0 - reflectance) * (ni / nt).det_powi(2) * layered_reference(indices, extinction, momentum, next, direction, depth - 1))
}

#[test]
fn normal_oblique_and_tir_reference() {
    let n = [1.0, 1.5, 2.4, 1.5, 1.0];
    let tau = [0.0, 0.07, 0.2, 0.07, 0.0];
    let normal = layered_reference(n, tau, 0.0, 0, 1, 15);
    assert!((normal - 0.3691305815762256).abs() < 1e-12);
    let oblique = layered_reference(n, tau, 0.35_f64.det_sin(), 0, 1, 15);
    assert!((oblique - 0.3642474170713081).abs() < 1e-12);
    // A ray starting inside the central layer with tangential momentum
    // above both adjacent IORs remains trapped in this reference model.
    assert_eq!(layered_reference(n, [0.0; 5], 1.6, 2, 1, 15), 0.0);
}

fn mean_rgb(exr: &[u8], w: usize, h: usize) -> [f64; 3] {
    assert_eq!(&exr[..8], &[118, 47, 49, 1, 2, 0, 0, 0]);
    let cstr_end = |i: usize| i + exr[i..].iter().position(|&b| b == 0).unwrap() + 1;
    let mut n = 8;
    while exr[n] != 0 {
        n = cstr_end(cstr_end(n));
        n += 4 + u32::from_le_bytes(exr[n..n + 4].try_into().unwrap()) as usize;
    }
    let mut rgb = [0.0; 3];
    for y in 0..h {
        let entry = n + 1 + y * 8;
        let row = u64::from_le_bytes(exr[entry..entry + 8].try_into().unwrap()) as usize;
        assert_eq!(u32::from_le_bytes(exr[row + 4..row + 8].try_into().unwrap()) as usize, 16 * w);
        for (c, plane) in [3, 2, 1].into_iter().enumerate() {
            for x in 0..w {
                let p = row + 8 + (plane * w + x) * 4;
                rgb[c] += f64::from(f32::from_le_bytes(exr[p..p + 4].try_into().unwrap()));
            }
        }
    }
    rgb.map(|v| v / (w * h) as f64)
}

// Subdivide each face, then shear using exact dyadic coordinates. This is
// a 48-triangle general closed shell, not a certified analytic cuboid.
fn retained_shell(mut body: ProductMesh) -> ProductMesh {
    let source = body.mesh.clone();
    let mut mesh = Mesh::default();
    for f in &source.triangles {
        let [a, b, c] = f.map(|i| source.positions[i as usize]);
        let (ab, bc, ca) = ((a + b) * 0.5, (b + c) * 0.5, (c + a) * 0.5);
        for triangle in [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]] {
            let at = mesh.positions.len() as u32;
            mesh.positions.extend(triangle.map(|p| Vec3::new(p.x + 0.25 * p.z, p.y, p.z)));
            mesh.triangles.push([at, at + 1, at + 2]);
            mesh.tri_face.push(0);
        }
    }
    body.mesh = Arc::new(mesh);
    body
}

fn nested_ior_witness(host: &ImageHost, serial: &mut u64, scale: u32, retained: bool, oblique: bool) -> R<()> {
    let angle: f64 = if oblique { 0.35 } else { 0.0 };
    let req: ImageRequest = serde_json::from_value(json!({
        "width":32,"height":32,"background":[0,0,0],"transparent_background":false,
        "camera":{"target":[0,0,0],"yaw":0.0,"pitch":std::f64::consts::FRAC_PI_2-angle,"distance":40.0,"fov":0.005}
    }))?;
    let opt: JobOptions = serde_json::from_value(json!({
        "samples":128,"seed":37,"max_depth":16,"linear_exr":true,"lighting":{"environment":[1,1,1]}
    }))?;
    let mut outer = cube("Outer IOR 1.5", 0.0);
    for p in &mut Arc::make_mut(&mut outer.mesh).positions {
        *p = *p * 2.0;
    }
    let mut inner = cube("Inner IOR 2.4", 0.0);
    let outer_tau = [0.07, 0.12, 0.2];
    let inner_tau = [0.2, 0.35, 0.5];
    outer.surface = Some(OpaqueSurface::new(Vec3::ZERO, 0.0, 0.5, 1.5)?);
    inner.surface = Some(OpaqueSurface::new(Vec3::ZERO, 0.0, 0.5, 2.4)?);
    outer.transmission = Some(Transmission::new(Vec3::new(outer_tau[0], outer_tau[1], outer_tau[2]), None)?);
    inner.transmission = Some(Transmission::new(Vec3::new(inner_tau[0], inner_tau[1], inner_tau[2]), None)?);
    if oblique {
        // Make the finite side boundaries unreachable in the depth-16
        // narrow-angle fixture, retaining the original layer thicknesses.
        for b in [&mut outer, &mut inner] {
            for p in &mut Arc::make_mut(&mut b.mesh).positions {
                *p = Vec3::new(p.x * 8.0, p.y * 8.0, p.z);
            }
        }
    }
    if retained {
        outer = retained_shell(outer);
        inner = retained_shell(inner);
    }
    *serial += 1;
    let (_, exr) = render(host, *serial, scene(vec![outer, inner]), &req, JobOptions { supersampling: scale, ..opt })?;
    let got = mean_rgb(&exr, 32, 32);
    let expected = std::array::from_fn::<_, 3, _>(|k| {
        layered_reference([1.0, 1.5, 2.4, 1.5, 1.0], [0.0, outer_tau[k], inner_tau[k], outer_tau[k], 0.0], angle.det_sin(), 0, 1, 15)
    });
    println!("scale {scale}: unequal-IOR nested retained={retained} oblique={oblique} mean {got:?}, path enumeration {expected:?}");
    for k in 0..3 {
        assert!((got[k] - expected[k]).abs() < 0.008, "nested unequal-IOR channel {k}: {} != {}", got[k], expected[k]);
    }
    Ok(())
}

fn contact_sequence(host: &ImageHost, serial: &mut u64, req: &ImageRequest, opt: JobOptions) -> R<()> {
    let mut metal = receiver();
    metal.name = "Metal contact surface".into();
    metal.surface = Some(OpaqueSurface::new(Vec3::new(0.7, 0.5, 0.2), 1.0, 0.35, 1.5)?);
    let offsets = [-1.9, -2.0, -2.1, -2.0, -1.9];
    let mut frames = Vec::new();
    for z in offsets {
        let mut glass = cube("Moving glass", 0.0);
        for p in &mut Arc::make_mut(&mut glass.mesh).positions {
            *p += Vec3::new(0.0, 0.0, z);
        }
        *serial += 1;
        frames.push(render(host, *serial, scene(vec![metal.clone(), glass]), req, opt)?);
    }
    assert!(frames[0] == frames[4], "repeat pose changed at separated contact");
    assert!(frames[1] == frames[3], "repeat pose changed at exact contact");
    assert!(frames[0] != frames[2], "moving contact did not change image");
    println!("scale {}: five moving metal/glass contact poses completed; repeated poses exact", opt.supersampling);
    Ok(())
}

fn coincident_witness(host: &ImageHost, serial: &mut u64, req: &ImageRequest, opt: JobOptions) -> R<()> {
    let mut a = receiver();
    a.color = [255, 30, 30];
    let mut b = a.clone();
    b.name = "Coincident blue".into();
    b.color = [30, 30, 255];
    let mut mesh = (*b.mesh).clone();
    // Different tessellation and traversal order, same geometric support.
    mesh.triangles.reverse();
    b.mesh = Arc::new(mesh);
    let original = scene(vec![a.clone(), b.clone()]);
    *serial += 1;
    let baseline = render(host, *serial, original, req, opt)?;
    Arc::make_mut(&mut a.mesh).triangles.reverse();
    Arc::make_mut(&mut b.mesh).triangles.reverse();
    *serial += 1;
    let reordered = render(host, *serial, scene(vec![a, b]), req, opt)?;
    assert!(baseline == reordered, "coincident surface changed after triangle reorder");
    println!("scale {}: coincident surfaces stable under triangle reorder", opt.supersampling);
    Ok(())
}

fn texture_witness(host: &ImageHost, strict: &ImageHost, serial: &mut u64, req: &ImageRequest, opt: JobOptions) -> R<()> {
    use solidcraft_render::{
        job::textures::{BaseColorMode, PlanarFrame, RuntimeTextures, TextureBinding, TextureMap},
        texture_input::MapRole,
    };
    // Original synthetic 2x2 constant-color PNG, not a document asset.
    let bytes = vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 6, 0, 0, 0, 114, 182, 13, 36, 0, 0, 0, 17, 73, 68,
        65, 84, 120, 156, 99, 144, 216, 23, 240, 31, 132, 25, 96, 12, 0, 72, 184, 8, 149, 245, 7, 30, 157, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96,
        130,
    ];
    let map = TextureMap::new(bytes.clone(), MapRole::BaseColor)?;
    let good = TextureBinding {
        body_index: 0,
        body_name: "Receiver".into(),
        frame: PlanarFrame { origin: [0.0, 0.0, -4.0], u: [32.0, 0.0, 0.0], v: [0.0, 32.0, 0.0] },
        normal_strength: 1.0,
        base_color: Some(map),
        normal: None,
        roughness: None,
        metallic: None,
        base_color_mode: BaseColorMode::Replace,
        flip_v: false,
    };
    let mut broken = good.clone();
    broken.metallic = Some(TextureMap::new(bytes, MapRole::Metallic)?);
    let sc = scene(vec![receiver()]);
    let mut plain = req.clone();
    plain.textures = None;
    let mut mapped = req.clone();
    mapped.textures = Some(Arc::new(RuntimeTextures::new(vec![good])?));
    let mut invalid = req.clone();
    invalid.textures = Some(Arc::new(RuntimeTextures::new(vec![broken])?));
    assert!(strict.prepare_submission(sc.clone(), invalid.clone(), opt, None, CancelToken::default()).is_err());
    *serial += 1;
    let a = render(host, *serial, sc.clone(), &plain, opt)?;
    *serial += 1;
    let b = render(host, *serial, sc.clone(), &mapped, opt)?;
    *serial += 1;
    let c = render(host, *serial, sc, &invalid, opt)?;
    assert!(a != b, "valid base-color map had no effect");
    assert!(b == c, "unsupported metallic map changed retained base-color map");
    println!("scale {}: incompatible metallic map removed, healthy base color byte-exact", opt.supersampling);
    Ok(())
}

fn main() -> R<()> {
    let tiled = std::env::args().any(|arg| arg == "--desktop-tiled");
    let (host, strict) = if tiled {
        (wavefront::desktop_tiled_final_host()?, wavefront::tiled_final_host()?)
    } else {
        (wavefront::automatic_host()?, wavefront::strict_automatic_host()?)
    };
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
        if tiled {
            contact_sequence(&host, &mut serial, &req, options)?;
            let mut damaged = scene(vec![receiver(), cube("Broken A", -10.), cube("Broken B", 0.), cube("Intact", 10.)]);
            for body in &mut damaged.meshes[1..3] {
                Arc::make_mut(&mut body.mesh).triangles[11] = [0, 0, 0];
            }
            assert!(strict.prepare_submission(damaged.clone(), req.clone(), options, None, CancelToken::default()).is_err());
            serial += 1;
            let repaired = render(&host, serial, damaged, &req, options)?;
            assert!(repaired != good, "all glass disappeared during local recovery");
            println!("scale {scale}: two damaged bodies with an intact neighbor completed");
            continue;
        }
        shadow_witness(&host, &mut serial, scale)?;
        nested_witness(&host, &strict, &mut serial, scale)?;
        nested_ior_witness(&host, &mut serial, scale, false, false)?;
        nested_ior_witness(&host, &mut serial, scale, true, false)?;
        nested_ior_witness(&host, &mut serial, scale, true, true)?;
        contact_sequence(&host, &mut serial, &req, options)?;
        coincident_witness(&host, &mut serial, &req, options)?;
        texture_witness(&host, &strict, &mut serial, &req, options)?;
    }
    Ok(())
}
