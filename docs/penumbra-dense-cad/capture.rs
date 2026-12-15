use solidcraft_engine::{Session, product_scene};
use std::{
    error::Error,
    fs,
    io::{BufWriter, Write},
    time::Instant,
};
fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().collect();
    solidcraft_engine_app::install();
    let t = Instant::now();
    let s = Session::new(solidcraft_io::read_design(&fs::read(&args[1])?)?);
    let scene = product_scene::extract(&s)?;
    let mut w = BufWriter::new(fs::File::create(&args[2])?);
    fn u(w: &mut impl Write, n: usize) -> std::io::Result<()> {
        w.write_all(&(n as u64).to_le_bytes())
    }
    u(&mut w, scene.meshes.len())?;
    let mut total = 0;
    for b in &scene.meshes {
        u(&mut w, b.name.len())?;
        w.write_all(b.name.as_bytes())?;
        w.write_all(&b.color)?;
        let surface = b.surface.map(|s| [s.base_color().x, s.base_color().y, s.base_color().z, s.metallic(), s.roughness(), s.dielectric_ior()]);
        w.write_all(&[u8::from(surface.is_some())])?;
        if let Some(s) = surface {
            for v in s {
                w.write_all(&v.to_le_bytes())?;
            }
        }
        for v in [&b.mesh.positions, &b.mesh.normals] {
            u(&mut w, v.len())?;
            for p in v {
                for f in [p.x, p.y, p.z] {
                    w.write_all(&f.to_le_bytes())?;
                }
            }
        }
        u(&mut w, b.mesh.triangles.len())?;
        total += b.mesh.triangles.len();
        for p in &b.mesh.triangles {
            for i in p {
                w.write_all(&i.to_le_bytes())?;
            }
        }
        u(&mut w, b.mesh.tri_face.len())?;
        for f in &b.mesh.tri_face {
            w.write_all(&f.to_le_bytes())?;
        }
        u(&mut w, b.faces.len())?;
        for f in &b.faces {
            w.write_all(&f.face.to_le_bytes())?;
            w.write_all(&f.color)?;
            let sf = f.surface.map(|s| [s.base_color().x, s.base_color().y, s.base_color().z, s.metallic(), s.roughness(), s.dielectric_ior()]);
            w.write_all(&[u8::from(sf.is_some())])?;
            if let Some(sf) = sf {
                for x in sf {
                    w.write_all(&x.to_le_bytes())?;
                }
            }
        }
    }
    w.flush()?;
    println!("CAPTURE bodies={} triangles={} seconds={:.6}", scene.meshes.len(), total, t.elapsed().as_secs_f64());
    Ok(())
}
