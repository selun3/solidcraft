//! Compare saved GPU setups without changing their documents. Use a fresh
//! output directory and pass path or wave as the fourth argument.
//! Optional overrides are shared by both modes and recorded in request.json.
use serde_json::{Value, json};
use solidcraft_engine::{
    Session,
    render::job::{JobId, Phase},
};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};
type R<T> = Result<T, Box<dyn std::error::Error>>;
fn main() -> R<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [input, name, output, executor] = a.as_slice() else {
        return Err("Usage: penumbra_optical_compare input.sc setup-name output-dir path|wave".into());
    };
    let out = Path::new(output);
    fs::create_dir(out)?;
    let clock = Instant::now();
    let wave = match executor.as_str() {
        "path" => false,
        "wave" => true,
        _ => return Err("unknown executor".into()),
    };
    solidcraft_engine_app::install();
    let mut s = Session::new(solidcraft_engine::io::read_design(&fs::read(input)?)?);
    s.register_render_job_host(if wave { solidcraft_gpu::wavefront::strict_automatic_host()? } else { solidcraft_gpu::path::host()? })?;
    solidcraft_engine::note!("open {}", clock.elapsed().as_secs_f64());
    let opened = clock.elapsed();
    s.execute("render.scene", &json!({}))?;
    let saved = s.execute("render.settings.get", &json!({"name":name}))?;
    let mut settings = saved["setup"].clone();
    assert_eq!(settings["job"]["method"], "gpu_path");
    settings["job"]["options"]["linear_exr"] = json!(true);
    if let Ok(n) = std::env::var("PENUMBRA_COMPARE_SPP") {
        settings["job"]["options"]["samples"] = json!(n.parse::<u32>()?);
    }
    if let Ok(n) = std::env::var("PENUMBRA_COMPARE_WIDTH") {
        let n = n.parse::<u32>()?;
        let width = settings["width"].as_u64().filter(|w| *w > 0).ok_or("missing width")?;
        let height = settings["height"].as_u64().ok_or("missing height")?;
        settings["width"] = json!(n);
        settings["height"] = json!(height.checked_mul(u64::from(n)).ok_or("height overflow")? / width);
    }
    if std::env::var_os("PENUMBRA_COMPARE_NO_SSS").is_some() {
        let mut removed = 0;
        for binding in settings["optics"].as_array_mut().ok_or("no optical bindings")? {
            if !binding["optics"]["subsurface"].is_null() {
                binding["optics"]["subsurface"] = Value::Null;
                removed += 1;
            }
        }
        if removed == 0 {
            return Err("no SSS binding to compare".into());
        }
    }
    let mut params = json!({"settings":settings,"experimental_executor":"wavefront_v2","replace":true});
    if !wave {
        params.as_object_mut().ok_or("params")?.remove("experimental_executor");
    }
    fs::write(out.join("request.json"), serde_json::to_vec_pretty(&params)?)?;
    let pf = s.execute("render.preflight", &params)?;
    fs::write(out.join("preflight.json"), serde_json::to_vec_pretty(&pf)?)?;
    solidcraft_engine::note!("preflight {} executor {}", clock.elapsed().as_secs_f64(), pf["resolved"]["executor"]);

    let expected = if wave { "wavefront-v2-experimental" } else { "gpu-path" };
    if pf["resolved"]["executor"] != expected {
        return Err("unexpected GPU executor".into());
    }

    let start = s.execute("render.start", &params)?;
    let id: JobId = serde_json::from_value(start["job"].clone())?;
    let handle = s.render_job_handle(id)?;
    solidcraft_engine::note!("submitted {}", clock.elapsed().as_secs_f64());
    let submitted = clock.elapsed();
    let status = match handle.wait_timeout(Duration::from_secs(900)) {
        Ok(v) => v,
        Err(e) => {
            let _ = handle.cancel();
            return Err(e.into());
        }
    };
    if status.progress.phase != Phase::Completed {
        let _ = handle.cancel();
        return Err(format!("job {:?}: {:?}", status.progress.phase, status.error).into());
    }
    solidcraft_engine::note!("completed {}", clock.elapsed().as_secs_f64());
    let frame = handle.frame()?.ok_or("missing frame")?;
    assert_eq!(json!(frame.info.width), pf["request"]["width"]);
    assert_eq!(json!(frame.info.height), pf["request"]["height"]);

    let ready = clock.elapsed();
    fs::write(out.join("render.png"), frame.png())?;
    fs::write(out.join("render.exr"), frame.linear_exr().ok_or("missing linear EXR")?)?;
    let receipt: Value = json!({"open_s":opened.as_secs_f64(),"prepare_submit_s":(submitted-opened).as_secs_f64(),"job_wait_s":(ready-submitted).as_secs_f64(),"write_s":(clock.elapsed()-ready).as_secs_f64(),"wall_seconds":clock.elapsed().as_secs_f64(),"image":frame.info,"preflight":pf});
    fs::write(out.join("receipt.json"), serde_json::to_vec_pretty(&receipt)?)?;
    Ok(())
}
