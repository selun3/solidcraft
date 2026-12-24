"""Generate a diagnostic patch on stdout. This never edits the source checkout."""
from pathlib import Path
import difflib
import sys

CORE = Path("crates/gpu/src/wavefront/core.rs")

SETUP = r'''
        // Probe builds require an explicit, new destination and one bounded scene.
        let root = std::path::PathBuf::from(std::env::var_os("PENUMBRA_SIDECAR").ok_or("missing PENUMBRA_SIDECAR")?);
        let sample = std::env::var("PENUMBRA_SAMPLE")?.parse::<u32>()?;
        let bounce = std::env::var("PENUMBRA_BOUNCE")?.parse::<u32>()?;
        if !root.is_absolute() || bounce >= depth || pixels == 0 || pixels > 1_000_000 || triangle_count > 262_144
            || sample >= 16_777_216 || adaptive.is_some() || caustic_data.is_some() || texture_data.is_some()
        {
            return Err(format!("unsupported capture envelope: pixels={pixels}, triangles={triangle_count}, sample={sample}, bounce={bounce}/{depth}, adaptive={}, caustics={}, textures={}, absolute={}",
                adaptive.is_some(), caustic_data.is_some(), texture_data.is_some(), root.is_absolute()).into());
        }
        // A procedural sky is also a packed HDR table. Preserve its exact upload.
        let hdr_binding = "@group(0) @binding(8) var<storage,read> hdr_map: HdrMap;";
        if source.contains("const HDR_ENABLED: bool = true;") != hdr_data.is_some()
            || source.contains(hdr_binding) != hdr_data.is_some()
        {
            return Err("unrecognized environment binding".into());
        }
        if let Some(data) = &hdr_data {
            if data.len() < 64 || data.len() as u64 > binding_limit {
                return Err("invalid environment capture size".into());
            }
            let width = u32::from_le_bytes(data[0..4].try_into()?);
            let height = u32::from_le_bytes(data[4..8].try_into()?);
            let count = u32::from_le_bytes(data[8..12].try_into()?);
            if width.checked_mul(height) != Some(count) || data.len() as u64 != 32 + 32 * u64::from(count) {
                return Err("invalid environment capture layout".into());
            }
        }
        let staging_size = 4 + u64::from(pixels) * (4 + 144 + 144 + 32) + camera.len() as u64;
        if staging_size > device.limits().max_buffer_size
            || u64::from(pixels) * 64 > u64::from(device.limits().max_storage_buffer_binding_size)
        {
            return Err("diagnostic buffers exceed device limits".into());
        }
        let mark = "    var h=trace(ray.o.xyz,ray.d.xyz,FAR,false,ray.medium.w,ray.state.y,low);";
        if source.matches(mark).count() != 1 || !source.contains("fn intersect(@builtin(global_invocation_id) id: vec3<u32>)") {
            return Err("unknown intersect ABI".into());
        }
        std::fs::create_dir(&root)?;
        let write = |name: &str, data: &[u8]| {
            std::io::Write::write_all(&mut std::fs::File::create_new(root.join(name))?, data)
        };
        write("geometry.bin", &geo)?;
        write("nodes.bin", &node)?;
        write("lights.bin", &light_data)?;
        if let Some(data) = &hdr_data {
            write("environment.bin", data)?;
        }
        write("source.wgsl", source.as_bytes())?;
        // Use exact numeric halves, never encode u32 sentinels as NaN floats.
        let source = std::borrow::Cow::<'_, str>::Owned(source.replace(mark, &format!("{mark}\n{}", r#"
    let sc_base = 2u * camera.dims.x * camera.dims.y + 2u * id.x;
    film[sc_base] = vec4<f32>(h.distance, f32(h.index & 65535u), f32(h.index >> 16u), f32(h.error & 65535u));
    film[sc_base + 1u] = vec4<f32>(f32(h.error >> 16u), f32(i), f32(id.x + 1u), f32(camera.dims.w));
"#)));
        write("probe.wgsl", source.as_bytes())?;
        write("layout.txt", format!("{pixels} {depth} {sample} {bounce} {} {triangle_count}\n",camera.len()).as_bytes())?;
        let sidecar = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("selected bounce"), size: staging_size, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
'''

BEFORE = '''
            let capture = ordinal == self.capture_sample && b == self.capture_bounce;
            let pixels = u64::from(self.pixels);
            let rays_size = pixels * 144;
            let inputs = 4 + pixels * 4;
            if capture {
                let current = if b % 2 == 0 { &self.q0 } else { &self.q1 };
                encoder.copy_buffer_to_buffer(current, 0, &self.sidecar, 0, inputs);
                encoder.copy_buffer_to_buffer(&self.capture_paths, 0, &self.sidecar, inputs, rays_size);
                encoder.clear_buffer(&self.film, pixels * 32, Some(pixels * 32));
            }
'''
AFTER = '''
            if capture {
                let hits = inputs + 2 * rays_size;
                encoder.copy_buffer_to_buffer(&self.capture_paths, 0, &self.sidecar, inputs + rays_size, rays_size);
                encoder.copy_buffer_to_buffer(&self.film, pixels * 32, &self.sidecar, hits, pixels * 32);
                encoder.copy_buffer_to_buffer(&self.params, 0, &self.sidecar, hits + pixels * 32, self.params.size());
            }
'''
READ = '''
        if (self.sample..end).contains(&self.capture_sample) {
            let slice = self.sidecar.slice(..);
            let (send, recv) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |r| { let _ = send.send(r); });
            self.wait(self.gpu.queue.submit([]))?;
            recv.recv_timeout(Duration::from_secs(5))??;
            let mut file = std::fs::File::create_new(self.capture_root.join("dispatch.bin"))?;
            std::io::Write::write_all(&mut file, &slice.get_mapped_range()?)?;
            self.sidecar.unmap();
        }
'''


def patch(source):
    def edit(old, new):
        nonlocal source
        if source.count(old) != 1:
            raise ValueError(f"unrecognized source: {old}")
        source = source.replace(old, new)
    edit("pub(super) struct Run {", """pub(super) struct Run {
    capture_sample: u32,
    capture_bounce: u32,
    capture_root: std::path::PathBuf,
    capture_paths: wgpu::Buffer,
    sidecar: wgpu::Buffer,""")
    marker = "        let binding_count = 8 + u32::from(caustic_data.is_some() || texture_data.is_some()) + u32::from(hdr_data.is_some());"
    edit(marker, SETUP + marker)
    edit('init("camera", &camera, B::UNIFORM | B::COPY_DST)', 'init("camera", &camera, B::UNIFORM | B::COPY_DST | B::COPY_SRC)')
    edit('empty("path states", u64::from(pixels) * 144, B::STORAGE)', 'empty("path states", u64::from(pixels) * 144, B::STORAGE | B::COPY_SRC)')
    edit("let queue_usage = B::STORAGE | B::COPY_DST | if occupancy { B::COPY_SRC } else { B::empty() };",
         "let queue_usage = B::STORAGE | B::COPY_DST | B::COPY_SRC;")
    edit('empty("linear film", film_bytes,', 'empty("linear film", u64::from(pixels)*64,')
    edit("            primitive_buffer: triangles,", """            capture_sample: sample,
            capture_bounce: bounce,
            capture_root: root,
            capture_paths: paths,
            sidecar,
            primitive_buffer: triangles,""")
    marker = "            dispatch(&mut encoder, bind, &self.pipelines.intersect, indirect);"
    edit(marker, BEFORE + marker + AFTER)
    edit("        self.sample = end;", READ + "        self.sample = end;")
    edit("        encoder.clear_buffer(&self.film, 0, None);",
         """        if self.sample != 0 || self.pixels != pixels { return Err("capture requires one film".into()); }
        encoder.clear_buffer(&self.film, 0, None);""")
    return source


if __name__ == "__main__":
    original = CORE.read_text()
    result = patch(original)
    sys.stdout.writelines(difflib.unified_diff(original.splitlines(True), result.splitlines(True), f"a/{CORE}", f"b/{CORE}"))
