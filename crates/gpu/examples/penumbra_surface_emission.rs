//! Native linear-radiance controls for explicit Wavefront surface emitters.
use serde_json::json;
use solidcraft_geom::{Mesh, MeshGeom};
use solidcraft_gpu::wavefront;
use solidcraft_kernel_api::Vec3;
use solidcraft_render::{
    ProductMesh, ProductScene,
    job::{CancelToken, EmissionSides, ImageHost, ImageRequest, JobId, JobOptions, Phase, RaytraceOptions, SurfaceEmission},
};
use std::{error::Error, sync::Arc, time::Duration};

type R<T> = Result<T, Box<dyn Error>>;
const W: usize = 32;
const H: usize = 32;

fn scene() -> ProductScene {
    let v = |x, y| Vec3::new(x, y, 0.0);
    let mesh = Arc::new(Mesh {
        positions: vec![v(-10., -10.), v(10., -10.), v(10., 10.), v(-10., 10.)],
        normals: vec![Vec3::new(0., 0., 1.); 4],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
        tri_face: vec![0; 2],
        ..Default::default()
    });
    let bounds = mesh.bounds();
    ProductScene {
        meshes: vec![ProductMesh {
            name: "Emitter".into(),
            mesh,
            color: [88, 123, 170],
            opacity: 1.,
            surface: None,
            transmission: None,
            faces: Vec::new(),
        }],
        bounds,
    }
}

fn input(pitch: f64, emission: Option<SurfaceEmission>) -> R<ImageRequest> {
    let mut r: ImageRequest = serde_json::from_value(json!({
        "width": W, "height": H, "background":[0,0,0], "transparent_background":true,
        "camera":{"target":[0,0,0],"yaw":0.0,"pitch":pitch,"distance":27,"fov":0.54}
    }))?;
    r.raytrace = emission.map(|e| RaytraceOptions { emissions: Some(vec![e]), ..Default::default() });
    Ok(r)
}

fn centre(exr: &[u8]) -> R<[f32; 4]> {
    assert_eq!(&exr[..8], &[118, 47, 49, 1, 2, 0, 0, 0]);
    let cstr_end = |i| -> R<usize> {
        Ok(i + exr.get(i..).ok_or("short EXR attribute string")?.iter().position(|&b| b == 0).ok_or("unterminated EXR string")? + 1)
    };
    let mut n = 8;
    while exr[n] != 0 {
        n = cstr_end(cstr_end(n)?)?;
        let size = u32::from_le_bytes(exr[n..n + 4].try_into()?) as usize;
        n += 4 + size;
    }
    let row_entry = n + 1 + H / 2 * 8;
    let row = u64::from_le_bytes(exr[row_entry..row_entry + 8].try_into()?) as usize;
    assert_eq!(u32::from_le_bytes(exr[row..row + 4].try_into()?) as usize, H / 2);
    assert_eq!(u32::from_le_bytes(exr[row + 4..row + 8].try_into()?) as usize, 16 * W);
    let mut abgr = [0.; 4];
    for (i, dst) in abgr.iter_mut().enumerate() {
        let p = row + 8 + (i * W + W / 2) * 4;
        *dst = f32::from_le_bytes(exr[p..p + 4].try_into()?);
    }
    Ok([abgr[3], abgr[2], abgr[1], abgr[0]])
}

fn sample(host: &ImageHost, serial: u64, pitch: f64, emission: Option<SurfaceEmission>, o: JobOptions) -> R<[f32; 4]> {
    let r = input(pitch, emission)?;
    let s = scene();
    host.admit(&s, &r, o)?;
    let prep = host.prepare_submission(s, r, o, None, CancelToken::default())?;
    let task = host.submit_prepared(JobId { session: 341, serial, generation: 1 }, 1, prep)?;
    let status = task.wait_timeout(Duration::from_secs(60))?;
    assert_eq!(status.progress.phase, Phase::Completed, "{status:?}");
    let frame = task.frame()?.ok_or("missing frame")?;
    centre(frame.linear_exr().ok_or("missing retained linear EXR")?)
}

fn native_command_witness() -> R<()> {
    use serde_json::Value;
    use solidcraft_engine::Session;
    solidcraft_engine_app::install();
    let mut session = Session::default();
    session.register_render_job_host(wavefront::automatic_host()?)?;
    session.execute("solid.box", &json!({"length":20,"width":20,"height":3,"body_name":"Native diffuser"}))?;
    let doc = session.doc.clone();
    let mut params = json!({
        "progressive":true,"experimental_executor":"wavefront_v2","samples":4,"seed":45,"max_depth":4,
        "linear_exr":true,"lighting":{"environment":[0.14,0.21,0.31]},
        "settings":{"width":W,"height":H,"camera":{"target":[10,10,1.5],"yaw":0.0,"pitch":1.3,"distance":27,"fov":0.54}}
    });
    let render = |s: &mut Session, p: &Value| -> R<[f32; 4]> {
        for command in ["render.preflight", "render.start"] {
            let r = s.execute(command, p)?;
            assert_eq!(r["resolved"]["executor"], wavefront::EXECUTOR_ID);
            if command == "render.start" {
                let work = s.render_job_handle(serde_json::from_value(r["job"].clone())?)?;
                let state = work.wait_timeout(Duration::from_secs(60))?;
                assert_eq!(state.progress.phase, Phase::Completed, "{state:?}");
                let frame = work.frame()?.ok_or("missing native emission frame")?;
                return centre(frame.linear_exr().ok_or("missing native emission master")?);
            }
        }
        unreachable!()
    };
    let before = render(&mut session, &params)?;
    params["raytrace"] = json!({"emissions":[{"body_index":0,"body":"Native diffuser","color":[0.125,0.5,1.0],"strength":2.0}]});
    params["replace"] = json!(true);
    let after = render(&mut session, &params)?;
    for (i, expected) in [0.25, 1.0, 2.0].into_iter().enumerate() {
        assert!((after[i] - before[i] - expected).abs() <= 2e-6, "channel {i}: {before:?} -> {after:?}");
    }
    let mut wrong = params.clone();
    wrong["raytrace"]["emissions"][0]["body"] = json!("not the captured body");
    for command in ["render.preflight", "render.start"] {
        let refusal = session.execute(command, &wrong).unwrap_err();
        assert!(refusal.to_string().contains("index and name disagree"), "{refusal}");
    }
    params.as_object_mut().unwrap().remove("experimental_executor");
    for command in ["render.preflight", "render.start"] {
        assert!(session.execute(command, &params).is_err(), "legacy GPU silently dropped emission");
    }
    assert!(Arc::ptr_eq(&doc, &session.doc), "lighting job changed the design");
    println!("native emission commands: preflight/start agree, document unchanged");
    Ok(())
}

fn main() -> R<()> {
    for (host, scale) in [(wavefront::automatic_host()?, 1), (wavefront::tiled_final_host()?, 2)] {
        let o: JobOptions = serde_json::from_value(json!({
            "samples":4,"seed":45,"max_depth":4,"linear_exr":true,"supersampling":scale,
            "lighting":{"environment":[0.14,0.21,0.31]}
        }))?;
        let mut e = SurfaceEmission { body_index: 0, body: "Emitter".into(), color: [0.125, 0.5, 1.0], strength: 2., sides: EmissionSides::Front };
        let base = sample(&host, 1, 1.3, None, o)?;
        assert!(base[..3].iter().all(|x| *x > 0.0));
        let on = sample(&host, 2, 1.3, Some(e.clone()), o)?;
        let base_back = sample(&host, 3, -1.3, None, o)?;
        let back_front = sample(&host, 4, -1.3, Some(e.clone()), o)?;
        assert_eq!(base_back, back_front);
        e.sides = EmissionSides::Both;
        let back_both = sample(&host, 5, -1.3, Some(e.clone()), o)?;
        for (reference, emitted) in [(base, on), (base_back, back_both)] {
            assert_eq!(reference[3], emitted[3]);
            assert_eq!(emitted[3], 1.);
            for (i, expected) in [0.25, 1.0, 2.0].into_iter().enumerate() {
                assert!((emitted[i] - reference[i] - expected).abs() <= 2e-6, "channel {i}: {reference:?} -> {emitted:?}");
            }
        }
        e.strength = 0.0;
        assert_eq!(sample(&host, 6, 1.3, Some(e.clone()), o)?, base);
        e.body = "not the captured body".into();
        let r = input(1.3, Some(e.clone()))?;
        for refusal in [
            host.admit(&scene(), &r, o).unwrap_err(),
            host.prepare_submission(scene(), r, o, None, CancelToken::default()).err().ok_or("bad name was admitted")?,
        ] {
            assert!(refusal.message.contains("index and name disagree"), "{refusal:?}");
        }
        assert!(wavefront::many_polished_optics_benchmark_host()?.admit(&scene(), &input(1.3, Some(e))?, o).is_err());
        println!("native emission x{scale}: positive radiance, preserved albedo/alpha, front/back/both, zero, and identity refusal");
    }
    native_command_witness()
}
