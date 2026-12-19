//! Native qualification of real point/spot intent, including the authored Opus rig.
use serde_json::{Value, json};
use solidcraft_engine::{Session, product_scene};
use solidcraft_gpu::wavefront;
use solidcraft_render::{
    ProductScene,
    job::{CancelToken, ImageHost, ImageRequest, JobId, JobOptions, Phase},
};
use std::{error::Error, fs, path::Path, time::Duration};
type R<T> = Result<T, Box<dyn Error>>;
fn render(host: &ImageHost, out: &Path, key: &str, i: u64, s: &ProductScene, v: &ImageRequest, l: Value, sp: u32) -> R<()> {
    let opts: JobOptions = serde_json::from_value(json!({"samples":sp,"seed":37,"max_depth":2,"linear_exr":true,"exposure_ev":0.0,"lighting":l}))?;
    let ready = host.prepare_submission(s.clone(), v.clone(), opts, None, CancelToken::default())?;
    let job = host.submit_prepared(JobId { session: 50, serial: i, generation: 1 }, 1, ready)?;
    let done = job.wait_timeout(Duration::from_secs(60))?;
    if done.progress.phase != Phase::Completed {
        return Err(format!("{key}: {:?}", done.error).into());
    }
    let f = job.frame()?.ok_or("missing frame")?;
    fs::write(out.join(format!("{key}.exr")), f.linear_exr().ok_or("missing EXR")?)?;
    fs::write(out.join(format!("{key}.png")), f.png())?;
    Ok(())
}
fn fixture(c: [f64; 3], len: f64) -> R<(ProductScene, ImageRequest)> {
    let mut s = Session::default();
    let [x, y, z] = c;
    s.execute("solid.box", &json!({"length":len,"width":len,"height":2.,"corner":[x-len/2.,y-len/2.,z-2.],"body_name":"Lambert radiometer"}))?;
    s.execute(
        "appearance.assign",
        &json!({"bodies":["Lambert radiometer"],"color":"#ffffff","opacity":1.0,
    "pbr":{"metallic":0.0,"roughness":0.5,"dielectric_ior":1.0}}),
    )?;
    let r = serde_json::from_value(json!({"width":96,"height":96,"background":[0,0,0],"transparent_background":true,
       "camera":{"target":c,"yaw":0.,"pitch":std::f64::consts::FRAC_PI_2,"distance":len/0.8*0.9,"fov":0.}}))?;
    Ok((product_scene::extract(&s)?, r))
}
fn full_preflight(input: &Path, shot: &str, out: &Path, tiled: bool) -> R<()> {
    let before = fs::read(input)?;
    let mut session = Session::new(solidcraft_io::read_design(&before)?);
    let doc = session.doc.clone();
    session.register_render_job_host(if tiled { wavefront::tiled_final_host()? } else { wavefront::host()? })?;
    let scene = session.execute("render.scene", &json!({}))?;
    let inventory = scene["bodies"].as_array().ok_or("missing original inventory")?;
    assert_eq!(inventory.len(), 511);
    assert_eq!(inventory.iter().map(|r| r["triangles"].as_u64().unwrap_or(0)).sum::<u64>(), 729874);
    let setup = session.execute("render.settings.get", &json!({"name":shot}))?;
    let before_features = [("surfaces", 104), ("coats", 6), ("optics", 30)];
    for (k, v) in before_features {
        assert_eq!(setup["setup"][k].as_array().ok_or("missing authored binding")?.len(), v);
    }
    let result = match session.execute("render.preflight", &json!({"setup":shot,"experimental_executor":"wavefront_v2"})) {
        Ok(checked) => json!({"admitted":true,"reported_executor":checked["resolved"]["executor"],"render_launched":false}),
        Err(e) => json!({"admitted":false,"actual_first_refusal":e.to_string(),"render_launched":false}),
    };
    assert!(std::sync::Arc::ptr_eq(&doc, &session.doc));
    assert_eq!(before, fs::read(input)?);
    let mut result = result;
    result["untouched_input"] = true.into();
    result["authored_scene_bodies"] = 511.into();
    result["authored_scene_triangles"] = 729874.into();
    result["authored_setup"] = shot.into();
    let mut f = std::fs::OpenOptions::new().create_new(true).write(true).open(out)?;
    std::io::Write::write_all(&mut f, &serde_json::to_vec_pretty(&result)?)?;
    Ok(())
}
#[path = "support/penumbra_linear.rs"]
mod linear;

// The two isolated controls carry disjoint spectra. Compare scene-linear
// radiance before exposure, so choosing only one branch or forgetting its
// inverse probability cannot pass by producing a bright but biased image.
fn mixed_regression(out: &Path) -> R<()> {
    fs::create_dir(out)?;
    let host = wavefront::strict_automatic_host()?;
    let (scene, camera) = fixture([0.; 3], 36.)?;
    let red = json!([{"direction":[0.,0.,1.],"color":[1.,0.,0.],"intensity":1.0}]);
    let blue = json!([{"center":[0.,0.,35.],"u":[12.,0.,0.],"v":[0.,-12.,0.],"radiance":[0.,0.,3.]}]);
    let sample = |name: &str, id: u64, rig: Value| -> R<[f64; 3]> {
        render(&host, out, name, id, &scene, &camera, rig, 128)?;
        let rgb = linear::mean_rgb(&fs::read(out.join(format!("{name}.exr")))?, 96, 96);
        assert!(rgb.iter().all(|v| v.is_finite() && *v >= 0.0));
        Ok(rgb)
    };
    let a = sample("directional", 1, json!({"directional_lights":red}))?;
    let b = sample("panel", 2, json!({"area_lights":blue}))?;
    let both = sample("mixed", 3, json!({"directional_lights":red,"area_lights":blue}))?;
    assert!(a[0] > 0.0 && b[2] > 0.0 && a[2] == 0.0 && b[0] == 0.0 && both[1] == 0.0);
    for c in [0, 2] {
        let expected = a[c] + b[c];
        assert!((both[c] - expected).abs() < 0.01 * expected, "{a:?} + {b:?} vs {both:?}");
    }
    let green = json!({"direction":[0.,3.,4.],"color":[0.,1.,0.],"intensity":1.0});
    let dual = json!([red[0], green]);
    let pair = sample("pair", 4, json!({"directional_lights":dual}))?;
    let all = sample("all", 5, json!({"directional_lights":dual,"area_lights":blue}))?;
    let mut eight = vec![red[0].clone(); 8];
    eight[0]["intensity"] = json!(0.0);
    eight[7] = green;
    let full = sample("eight", 6, json!({"directional_lights":eight}))?;
    let reference = [a[0], 0.8 * a[0], b[2]];
    for (actual, expected) in [(pair, [reference[0], reference[1], 0.]), (all, reference), (full, [6. * a[0], reference[1], 0.])] {
        for (v, target) in actual.into_iter().zip(expected) {
            assert!((v - target).abs() <= 0.01 * target, "{actual:?} vs {expected:?}");
        }
    }
    // A normal-facing Lambert receiver under a uniform solar disk
    // integrates to radiance * sin(radius)^2. At pi/6 this is exactly 1/4.
    let disk = json!({"direction":[0.,0.,1.],"radiance":[0.,1.,0.],"angular_radius_rad":std::f64::consts::FRAC_PI_6});
    let solar = sample("sun", 7, json!({"sun":disk}))?;
    let combined = sample("sun-mixed", 8, json!({"sun":disk,"directional_lights":red,"area_lights":blue}))?;
    assert!(solar[0] == 0. && solar[2] == 0. && (solar[1] - 0.25).abs() < 0.0025, "{solar:?}");
    for (v, target) in combined.into_iter().zip([a[0], 0.25, b[2]]) {
        assert!((v - target).abs() <= 0.01 * target, "{combined:?}");
    }
    // A disk centred on the horizon still illuminates the receiver.
    // Integrate the positive cosine on half the cap, divided by pi.
    let mut horizon = disk.clone();
    horizon["direction"] = json!([1., 0., 0.]);
    let grazing = sample("sun-grazing", 9, json!({"sun":horizon}))?;
    let expected = (std::f64::consts::FRAC_PI_6 - 3.0_f64.sqrt() / 4.0) / std::f64::consts::PI;
    assert!((grazing[1] - expected).abs() < 0.01 * expected, "{grazing:?} vs {expected}");
    // Smallest legal radius. A million units of radiance should yield
    // almost exactly one, even when 1-cos(r) loses precision in f32.
    let mut tiny = disk;
    tiny["angular_radius_rad"] = json!(0.001);
    tiny["radiance"] = json!([0., 1.0e6, 0.]);
    let narrow = sample("sun-narrow", 10, json!({"sun":tiny}))?;
    assert!((narrow[1] - 1.).abs() < 0.00001, "{narrow:?}");
    fs::write(out.join("solar.json"), serde_json::to_vec_pretty(&json!({"solar":solar,"combined":combined,"grazing":grazing,"narrow":narrow}))?)?;
    fs::write(out.join("directions.json"), serde_json::to_vec_pretty(&json!({"pair":pair,"all":all,"eight":full,"reference":reference}))?)?;
    fs::write(out.join("mixed.json"), serde_json::to_vec_pretty(&json!({"directional":a,"panel":b,"mixed":both}))?)?;
    Ok(())
}

fn main() -> R<()> {
    solidcraft_engine_app::install();
    let a = std::env::args_os().collect::<Vec<_>>();
    if a.len() == 3 && a[1] == "--mixed-regression" {
        return mixed_regression(Path::new(&a[2]));
    }
    if a.len() == 5 && (a[1] == "--full-preflight" || a[1] == "--full-preflight-tiled") {
        return full_preflight(Path::new(&a[2]), a[3].to_str().ok_or("invalid shot name")?, Path::new(&a[4]), a[1] == "--full-preflight-tiled");
    }
    if a.len() != 4 {
        return Err("usage: penumbra_opus_punctual_lighting OPUS_SETUP.json NEW_OUT all|quick".into());
    }
    let settings: Value = serde_json::from_slice(&fs::read(&a[1])?)?;
    let rig = settings["setup"]["job"]["options"]["lighting"].clone();
    let areas = rig["area_lights"].as_array().ok_or("missing original area rig")?;
    let points = rig["punctual_lights"].as_array().ok_or("missing original point/spot rig")?;
    assert_eq!(areas.len(), 4);
    assert_eq!(points.len(), 7);
    let out = Path::new(&a[2]);
    fs::create_dir(out)?;
    let n = if a[3] == "quick" { 64 } else { 384 };
    let host = wavefront::host()?;
    let (plane, r) = fixture([0., 0., 0.], 36.)?;
    let point = |z, min, cone| {
        json!({"position_mm":[0.,0.,z],"color":[1.,0.5,0.25],"intensity":1.0,
       "reference_distance_mm":20.,"minimum_distance_mm":min,"cone":cone})
    };
    let directs = |v: Value| json!({"environment":[0,0,0],"punctual_lights":[v]});
    let none = Value::Null;
    render(&host, out, "point-20", 1, &plane, &r, directs(point(20., 1., none.clone())), 8)?;
    render(&host, out, "point-40", 2, &plane, &r, directs(point(40., 1., none.clone())), 8)?;
    let spot = json!({"emitted_axis":[0.,0.,-1.],"inner_half_angle_radians":0.18,"outer_half_angle_radians":0.5});
    render(&host, out, "spot", 3, &plane, &r, directs(point(20., 1., spot)), 8)?;
    render(&host, out, "near-cutoff", 4, &plane, &r, directs(point(10., 20., none)), 8)?;
    let mut bad = rig.clone();
    bad["directional_lights"] = json!([{"direction":[0.0,0.6,0.8],"color":[1.,1.,1.],"intensity":1.0}]);
    render(&host, out, "mixed-directional", 8, &plane, &r, bad.clone(), n)?;
    let extra = bad["directional_lights"][0].clone();
    bad["directional_lights"] = json!([extra, extra]);
    render(&host, out, "two-directionals", 9, &plane, &r, bad, n)?;
    let (target, camera) = fixture([0., 0., 90.], 180.)?;
    let mut both = rig.clone();
    both["environment"] = json!([0, 0, 0]);
    let mut only_a = both.clone();
    only_a["punctual_lights"] = json!([]);
    let mut only_p = both.clone();
    only_p["area_lights"] = json!([]);
    render(&host, out, "opus-rig-combined", 5, &target, &camera, both, n)?;
    render(&host, out, "opus-rig-only-area", 6, &target, &camera, only_a, n)?;
    render(&host, out, "opus-rig-only-punctual", 7, &target, &camera, only_p, n)?;
    fs::write(
        out.join("proof.json"),
        serde_json::to_vec_pretty(&json!({"exact_original_lights":11,"receiver_fixture_only":true,
    "samples_for_combined":n,"two_directionals_rendered":true}))?,
    )?;
    Ok(())
}
