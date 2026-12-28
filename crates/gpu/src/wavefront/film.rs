//! Explicit native final-render path; the existing interactive job remains unchanged.
use super::*;

const DEFAULT_TILE: [u32; 2] = [256, 128];

/// A bounded output raster and an integer supersampling grid. Tile sizes are in
/// output pixels, ensuring that every reconstruction footprint stays in one tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilmPlan {
    output: [u32; 2],
    scale: u32,
    tile: [u32; 2],
}
impl FilmPlan {
    pub fn new(width: u32, height: u32, scale: u32) -> Result<Self> {
        Self::with_tile(width, height, scale, DEFAULT_TILE)
    }

    pub fn with_tile(width: u32, height: u32, scale: u32, tile: [u32; 2]) -> Result<Self> {
        solidcraft_render::job::linear_exr::encoded_limit(width, height)?;
        if !matches!(scale, 1 | 2) || tile.contains(&0) {
            return Err(invalid("Penumbra film needs supersampling 1 or 2 and a nonempty tile"));
        }
        let tile = [tile[0].min(width), tile[1].min(height)];
        let sampled = tile.map(|side| u64::from(side) * u64::from(scale));
        if sampled.iter().any(|side| *side > LIMITS.max_dimension) || sampled[0] * sampled[1] > BENCHMARK_MAX_PIXELS {
            return Err(JobError::new(ErrorCode::LimitExceeded, "Penumbra film tile exceeds its native scratch envelope"));
        }
        Ok(Self { output: [width, height], scale, tile })
    }

    pub fn output_size(self) -> [u32; 2] {
        self.output
    }
    pub fn sampled_size(self) -> [u32; 2] {
        self.output.map(|side| side * self.scale)
    }
    pub fn tile_count(self) -> u32 {
        self.output[0].div_ceil(self.tile[0]) * self.output[1].div_ceil(self.tile[1])
    }
    pub fn sampled_tile_size(self) -> [u32; 2] {
        self.tile.map(|side| side * self.scale)
    }
    pub fn scanline_band_bytes(self) -> u64 {
        u64::from(self.output[0]) * u64::from(self.tile[1]) * 16
    }
}

/// Trace a still and deliver ordered, coverage-premultiplied scene-linear RGBA32
/// rows. No tone mapping, denoising, interpolation, or silent feature fallback.
/// The callback owns publication policy: discard its sink on any error.
/// Device, geometry, texture storage and pipelines are prepared once per still.
pub fn render_linear_scanlines(
    scene: &ProductScene,
    request: &ImageRequest,
    options: JobOptions,
    plan: FilmPlan,
    cancel: &CancelToken,
    row: impl FnMut(u32, &[[f32; 4]]) -> Result<()>,
) -> Result<()> {
    LinearScanlineSession::default().render(scene, request, options, plan, cancel, row)
}

/// Explicit sequential scanline session. Lazily opens a native device and
/// retains it across successful stills. Every render rebuilds its capture
/// and owns fresh film and queue state. Dropping the session releases the
/// retained device; errors discard it before another render can start.
/// The caller owns output publication and must discard incomplete sinks.
#[derive(Default)]
pub struct LinearScanlineSession {
    gpu: Option<Arc<Device>>,
    layout: Option<Arc<LayoutCache>>,
    device_opens: u64,
}

impl LinearScanlineSession {
    /// Number of successfully opened devices, for sequence qualification.
    #[doc(hidden)]
    pub fn device_opens(&self) -> u64 {
        self.device_opens
    }

    /// Logical atlas upload statistics for qualification, if enabled.
    #[doc(hidden)]
    pub fn atlas_stats(&self) -> Option<ScanlineAtlasStats> {
        self.gpu.as_ref().and_then(|gpu| gpu.atlas_stats())
    }

    /// CPU layout statistics on the current session, if explicitly enabled.
    #[doc(hidden)]
    pub fn layout_stats(&self) -> Option<LayoutStats> {
        self.layout.as_ref().and_then(|cache| cache.snapshot().ok())
    }

    /// Logical geometry upload counters on the current session device.
    #[doc(hidden)]
    pub fn geometry_stats(&self) -> Option<ScanlineGeometryStats> {
        self.gpu.as_ref().and_then(|gpu| gpu.geometry_stats())
    }
    /// Successful canonical threaded conversions on the current device.
    #[doc(hidden)]
    pub fn threaded_conversions(&self) -> u64 {
        self.gpu.as_ref().map_or(0, |gpu| gpu.threaded_conversions())
    }

    pub fn render(
        &mut self,
        scene: &ProductScene,
        request: &ImageRequest,
        options: JobOptions,
        plan: FilmPlan,
        cancel: &CancelToken,
        row: impl FnMut(u32, &[[f32; 4]]) -> Result<()>,
    ) -> Result<()> {
        let result = self.render_inner(scene, request, options, plan, cancel, row);
        if result.is_err() {
            self.gpu = None;
            self.layout = None;
        }
        result
    }

    fn render_inner(
        &mut self,
        scene: &ProductScene,
        request: &ImageRequest,
        mut options: JobOptions,
        plan: FilmPlan,
        cancel: &CancelToken,
        mut row: impl FnMut(u32, &[[f32; 4]]) -> Result<()>,
    ) -> Result<()> {
        let diagnostic = std::env::var_os("PENUMBRA_BENCH_DIAGNOSTICS").is_some();
        let start = std::time::Instant::now();
        cancel.check()?;
        if [request.width, request.height] != plan.output || options.supersampling != plan.scale {
            return Err(invalid("Penumbra film plan differs from output or supersampling request"));
        }
        // Supersampling is addressed by the global sampled raster, not applied again to individual tiles.
        options.supersampling = 1;
        let [tw, th] = plan.sampled_tile_size();
        let mut tile_request = request.clone();
        tile_request.width = tw;
        tile_request.height = th;
        check_request(&tile_request, options)?;
        let gpu = match &self.gpu {
            Some(gpu) if gpu.available() => gpu.clone(),
            _ => {
                let mut device = Device::open_normal().map_err(device_error)?;
                if std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_SCANLINE_ATLAS").as_deref() == Some(std::ffi::OsStr::new("1")) {
                    device.enable_scanline_atlas();
                }
                if std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_SCANLINE_GEOMETRY").as_deref() == Some(std::ffi::OsStr::new("1")) {
                    device.enable_scanline_geometry();
                }
                self.layout = (std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_SCANLINE_LAYOUT").as_deref() == Some(std::ffi::OsStr::new("1")))
                    .then(|| Arc::new(LayoutCache::scanline()));
                let gpu = Arc::new(device);
                self.gpu = Some(gpu.clone());
                self.device_opens = self.device_opens.saturating_add(1);
                gpu
            }
        };
        let opened = start.elapsed();
        let prep_start = std::time::Instant::now();
        let executor = Executor {
            gpu,
            caustic: None,
            workload: Workload::Standard,
            brush: Vec::new(),
            layout: self.layout.as_ref().map(|cache| (cache.clone(), true)),
        };
        let trace = FilmTrace { plan, options, extra_rt: None };
        let (mut run, studio, sun, rgb, glass) = prepare_run(&executor, scene, request, &tile_request, trace, cancel)?;
        let [fw, fh] = plan.sampled_size();
        let [width, height] = plan.output;
        let [tile_w, tile_h] = plan.tile;
        let scale = plan.scale;
        let mut band = Vec::new();
        let capacity = (width * tile_h) as usize;
        band.try_reserve_exact(capacity).map_err(|e| JobError::new(ErrorCode::AllocationFailed, e.to_string()))?;
        band.resize(capacity, [0.0; 4]);

        let preparation = prep_start.elapsed();
        let mut trace = std::time::Duration::ZERO;
        let mut readback = std::time::Duration::ZERO;
        let mut sink = std::time::Duration::ZERO;
        for y in (0..height).step_by(tile_h as usize) {
            let h = tile_h.min(height - y);
            for x in (0..width).step_by(tile_w as usize) {
                cancel.check()?;
                let w = tile_w.min(width - x);
                let sw = w * scale;
                let sh = h * scale;
                if x != 0 || y != 0 {
                    tile_request.width = sw;
                    tile_request.height = sh;
                    let camera = camera_window(&tile_request, options, &studio, sun, rgb, &glass, [fw, fh, x * scale, y * scale])?;
                    run.reset_tile(&camera, sw * sh).map_err(device_error)?;
                }
                let trace_start = std::time::Instant::now();
                while run.sample < options.samples {
                    cancel.check()?;
                    run.pass_until(options.samples, false).map_err(device_error)?;
                }
                cancel.check()?;
                if diagnostic {
                    trace += trace_start.elapsed();
                }
                let read_start = std::time::Instant::now();
                let raw = run.snapshot_in_tile(x, y, w, scale).map_err(device_error)?;
                merge_tile(plan, x, w, h, &raw, &mut band);
                if diagnostic {
                    readback += read_start.elapsed();
                }
            }
            let sink_start = std::time::Instant::now();
            for j in 0..h {
                cancel.check()?;
                let start = (j * width) as usize;
                row(y + j, &band[start..start + width as usize])?;
            }
            if diagnostic {
                sink += sink_start.elapsed();
            }
        }
        cancel.check()?;
        run.finish_scanlines();
        if diagnostic {
            eprintln!(
                "PERF_PHASE,{:.6},{:.6},{:.6},{:.6},{:.6},{:.6}",
                opened.as_secs_f64() * 1000.,
                preparation.as_secs_f64() * 1000.,
                trace.as_secs_f64() * 1000.,
                readback.as_secs_f64() * 1000.,
                sink.as_secs_f64() * 1000.,
                start.elapsed().as_secs_f64() * 1000.
            );
        }
        Ok(())
    }

    /// Deliver ordered display RGBA8 rows with a single bounded row buffer.
    /// No PNG/EXR is created. The caller must commit its sink only on success.
    /// Full-image finishing and linear-master output are explicitly refused.
    pub fn render_rgba8(
        &mut self,
        scene: &ProductScene,
        request: &ImageRequest,
        options: JobOptions,
        plan: FilmPlan,
        cancel: &CancelToken,
        mut row: impl FnMut(u32, &[u8]) -> Result<()>,
    ) -> Result<()> {
        cancel.check()?;
        if options.linear_exr || options.denoise || !options.finishing.is_identity() || options.backdrop.is_some() {
            return Err(invalid("Penumbra direct RGBA8 requires row-local display without a linear master or finishing"));
        }
        let display = Presentation {
            exposure_ev: options.exposure_ev,
            tone_map: options.tone_map,
            background: request.background,
            transparent_background: request.transparent_background,
            ..Default::default()
        }
        .display(request.width, request.height)?;
        let len = (request.width as usize).checked_mul(4).ok_or_else(|| invalid("RGBA8 row overflow"))?;
        let mut bytes = Vec::new();
        reserve(&mut bytes, len)?;
        bytes.resize(len, 0);
        self.render(scene, request, options, plan, cancel, |y, pixels| {
            display.encode_at(pixels, &mut bytes, cancel, y as usize * request.width as usize)?;
            cancel.check()?;
            row(y, &bytes)
        })
    }
}

fn run_setup_error(error: Box<dyn std::error::Error + Send + Sync>) -> JobError {
    if let Some(job) = error.downcast_ref::<JobError>()
        && job.code == ErrorCode::Cancelled
    {
        return job.clone();
    }
    device_error(error)
}

// Keep the full-film decision with the tile geometry. A setup recheck
// using just one tile must never upgrade an unbudgeted run.
#[derive(Clone, Copy)]
struct FilmTrace {
    plan: FilmPlan,
    options: JobOptions,
    extra_rt: Option<core::RtPlan>,
}

struct PlannedFilm {
    trace: FilmTrace,
    tile: ImageRequest,
    admission: Admission,
    pipeline: bool,
}

// The small-film route is optional. Only add the charge when the whole
// job fits, including the output, display denoise and retained EXR.
fn reserve_film_rt(extra: core::RtPlan, total: u64, limit: u64) -> (core::RtPlan, u64) {
    let bytes = extra.reserve();
    if total.checked_add(bytes).is_some_and(|sum| sum <= limit) {
        (extra, bytes)
    } else {
        (core::RtPlan::Skip("insufficient film budget for optional RT"), 0)
    }
}

// Admission, validation and begin each recompute the layout. Keep volatile
// telemetry out of tile and overlap selection. It can veto a funded route
// at dispatch, but cannot change the lease or promote a rejected route.
fn dispatch_film_rt(route: core::RtPlan, admitted: u64, check: impl FnOnce(core::RtPlan, u64) -> core::RtPlan) -> core::RtPlan {
    let charge = route.reserve();
    if charge == 0 {
        return route;
    }
    let Some(film) = admitted.checked_sub(charge) else {
        return core::RtPlan::Skip("insufficient film budget for optional RT");
    };
    check(route, film)
}

#[test]
fn rt_film_telemetry_only_vetoes_a_funded_route() {
    use super::core::RtPlan;
    for leaves in [true, false] {
        let candidate = RtPlan::Candidate { leaves, bound: 327680 };
        let film = 128 << 20;
        let band = 4 << 20;
        let limit = film + candidate.reserve();
        let (denied, bytes) = reserve_film_rt(candidate, film, limit - 1);
        assert_eq!(bytes, 0);
        assert_eq!(dispatch_film_rt(denied, film, |_, _| panic!("unfunded RT")), denied);
        let (route, bytes) = reserve_film_rt(candidate, film, limit + band);
        assert_eq!(route, candidate);
        let admitted = film + bytes + band;
        let skipped = RtPlan::Skip("pressure");
        for available in [None, Some(admitted - 1), Some(admitted)] {
            let actual = dispatch_film_rt(route, admitted, |plan, ordinary| {
                assert_eq!(ordinary, film + band);
                if available.is_some_and(|free| free >= ordinary + plan.reserve()) { plan } else { skipped }
            });
            assert_eq!(actual, if available == Some(admitted) { candidate } else { skipped });
        }
        assert!(matches!(dispatch_film_rt(route, bytes - 1, |_, _| panic!("invalid charge")), RtPlan::Skip(_)));
    }
}

#[test]
fn rt_auto_film_reservation_keeps_ordinary_work_at_the_memory_limit() {
    use super::core::RtPlan;
    let extra = RtPlan::Candidate { leaves: true, bound: 4096 };
    let bytes = extra.reserve();
    let limit = 128 << 20;
    assert_eq!(reserve_film_rt(extra, limit - bytes, limit), (extra, bytes));
    for (total, cap) in [(limit - bytes + 1, limit), (limit, limit), (u64::MAX - bytes + 1, u64::MAX)] {
        let (route, charge) = reserve_film_rt(extra, total, cap);
        assert!(matches!(route, RtPlan::Skip(_)));
        assert_eq!(charge, 0);
        assert_eq!(route.reserve(), 0);
    }
}

fn prepare_run(
    executor: &Executor,
    scene: &ProductScene,
    request: &ImageRequest,
    tile_request: &ImageRequest,
    trace: FilmTrace,
    cancel: &CancelToken,
) -> Result<(Run, Studio, V3, V3, Vec<OpticalVolume>)> {
    let FilmTrace { plan, options, extra_rt } = trace;
    let [tw, th] = plan.sampled_tile_size();
    let limits = executor.admit(scene, tile_request, options)?;

    let (studio, sun, rgb) = benchmark_lighting(image_lighting_options(options, request), request.camera.target, &executor.gpu)?;
    let [fw, fh] = plan.sampled_size();
    let (geometry, glass) = prepare_scene_geometry(
        scene,
        tile_request,
        options,
        executor.workload,
        limits.triangle_count() as usize,
        cancel,
        executor.gpu.recovers_scene(),
        |glass| camera_window(tile_request, options, &studio, sun, rgb, glass, [fw, fh, 0, 0]).map(|_| ()),
    )?;
    let lights = executor.gpu.pack_studio(&studio, &surface_emission::resolve(scene, request)?).map_err(|e| invalid(e.to_string()))?;
    let textures = request
        .textures
        .as_deref()
        .map(|maps| {
            let policy = executor.workload.atlas_for(maps);
            let selected = textured::select_maps(
                &executor.gpu,
                maps,
                scene,
                request.camera.target,
                options,
                policy,
                executor.gpu.recovers_scene(),
                Some(cancel),
            )?;
            selected.as_ref().map(|m| textured::pack(&executor.gpu, m, scene.meshes.len(), request.camera.target, cancel, policy)).transpose()
        })
        .transpose()?
        .flatten();
    let camera = camera_window(tile_request, options, &studio, sun, rgb, &glass, [fw, fh, 0, 0])?;
    cancel.check()?;
    let run = Run::new_with_cancel(
        executor.gpu.clone(),
        camera,
        lights,
        None,
        geometry,
        tw * th,
        options.max_depth,
        executor.layout.as_ref().map(|(cache, enable)| (cache.as_ref(), *enable && glass.is_empty())),
        textures,
        None,
        options.aging.active(),
        request.environment.as_deref().map(|source| hdr_environment::pack(source, cancel)).transpose()?,
        extra_rt.unwrap_or_else(|| executor.rt_plan(scene, limits.triangle_count())),
        Some(cancel),
    )
    .map_err(run_setup_error)?;
    Ok((run, studio, sun, rgb, glass))
}

// This is an address-space ceiling, not a budget granted to the job.
// Tiled executors are installed in native ImageHost, which leases the
// complete estimate against measured RAM/cgroup and concurrent jobs.
// Keep separate limits for negotiated GPU buffers.
pub(super) const TILED_HOST_POOL_CEILING: u64 = ImageHost::registered_pool_ceiling_bytes();
const _: () = assert!(super::LIMITS.max_dimension <= 8192);

/// Route a native image job to bounded film tiles without changing the
/// registered interactive executor or the document's renderer selection.
#[doc(hidden)]
pub fn tiled_final_host() -> Result<ImageHost> {
    open_tiled_host(false)
}

/// Desktop Final should preserve recoverable work regardless of film layout.
/// Keep the qualification entry point strict for optical diagnostics.
pub fn desktop_tiled_final_host() -> Result<ImageHost> {
    open_tiled_host(true)
}

fn open_tiled_host(recover: bool) -> Result<ImageHost> {
    let gpu = Device::open_tiled_final().map_err(device_error)?;
    let gpu = Arc::new(if recover { gpu.with_scene_recovery() } else { gpu });
    let base = Executor { gpu, caustic: None, workload: Workload::TiledFinal, brush: Vec::new(), layout: None };
    ImageHost::with_executor(Arc::new(TiledExecutor { base }))
}
pub(super) struct TiledExecutor {
    base: Executor,
}
impl TiledExecutor {
    pub(super) fn new(base: Executor) -> Self {
        Self { base }
    }

    fn layout(request: &ImageRequest, mut options: JobOptions, large: bool) -> Result<(FilmPlan, ImageRequest, JobOptions)> {
        options.validate()?;
        let plan = if large && options.supersampling == 1 {
            FilmPlan::with_tile(request.width, request.height, 1, [512, 256])?
        } else {
            FilmPlan::new(request.width, request.height, options.supersampling)?
        };
        if options.denoise {
            if options.supersampling != 1
                || request.textures.is_some()
                || options.lens.is_some_and(|l| l.aperture_radius_mm > 0.0)
                || options.aging.active()
                || !options.denoise_settings.is_default()
                || options.denoise_diagnostics
            {
                return Err(invalid("Penumbra display denoise requires default controls, 1x sampling, pinhole and untextured surfaces"));
            }
            // Filtering belongs to the output film, never the individual trace tiles.
            options.denoise = false;
        }
        options.supersampling = 1;
        let mut tile = request.clone();
        [tile.width, tile.height] = plan.sampled_tile_size();
        Ok((plan, tile, options))
    }
    fn planned(&self, scene: &ProductScene, request: &ImageRequest, options: JobOptions) -> Result<PlannedFilm> {
        // Freeze policy across lease, validation and execution. Never use live free RAM here.
        static MODE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let mode = MODE.get_or_init(|| std::env::var("SOLIDCRAFT_EXPERIMENTAL_LARGE_TILES").unwrap_or_else(|_| "auto".into()));
        let denoise = options.denoise;
        if denoise && (scene.has_transmission() || scene_uses_subsurface(scene)) {
            return Err(invalid("Penumbra display denoise has no certified refracted or subsurface guide"));
        }
        let candidate = |large| {
            let (plan, tile, options) = Self::layout(request, options, large)?;
            let mut a = self.base.admit(scene, &tile, options)?;
            let pixels = u64::from(request.width) * u64::from(request.height);
            let full_exr = if options.linear_exr { solidcraft_render::job::linear_exr::encoded_limit(request.width, request.height)? } else { 0 };
            if denoise {
                let window = u64::from(request.width) * u64::from(request.height.min(BAND_ROWS + 2 * HALO));
                if window * 96 > self.base.gpu.geometry_binding_limit() {
                    return Err(invalid("Penumbra denoise guide window exceeds the GPU storage binding limit"));
                }
                a.pixel_scratch_bytes += pixels * 16 + window * 256;
            }
            a.encoded_limit = pixels * 8 + 65536;
            a.pixel_scratch_bytes += pixels * 4 + plan.scanline_band_bytes();
            if read_mode() == Some(2) {
                a.pixel_scratch_bytes += u64::from(tile.width) * u64::from(tile.height) * 32;
            }
            a.preparation_bytes += u64::from(request.width) * 16 + 4096;
            a.estimated_total_bytes = [a.geometry_bytes, a.pixel_scratch_bytes, a.preparation_bytes, a.encoded_limit, full_exr]
                .into_iter()
                .try_fold(0_u64, |sum, term| sum.checked_add(term))
                .ok_or_else(|| JobError::new(ErrorCode::LimitExceeded, "Penumbra tiled film memory estimate overflow"))?;
            if a.estimated_total_bytes > self.memory_limit_bytes() {
                return Err(JobError::new(ErrorCode::LimitExceeded, "Penumbra tiled film exceeds its bounded encode and working memory"));
            }
            let mut trace = FilmTrace { plan, options, extra_rt: None };
            if plan.scale == 1 && options.adaptive.is_none() && options.volume.is_none() {
                let samples = pixels * u64::from(options.samples);
                if let Some(extra) = self.base.rt_plan(scene, a.triangle_count()).film_extension(scene, samples) {
                    let (route, charge) = reserve_film_rt(extra, a.estimated_total_bytes, self.memory_limit_bytes());
                    trace.extra_rt = Some(route);
                    a.preparation_bytes += charge;
                    a.estimated_total_bytes += charge;
                }
            }
            // Reserve a second band only if it cannot displace the selected tile plan.
            let extra = plan.scanline_band_bytes();
            let pipeline = !denoise
                && overlap(plan, options.samples)
                && a.estimated_total_bytes.saturating_add(extra) <= self.memory_limit_bytes().saturating_mul(3) / 4;
            if pipeline {
                a.pixel_scratch_bytes += extra;
                a.estimated_total_bytes += extra;
            }
            Ok(PlannedFilm { trace, tile, admission: a, pipeline })
        };
        if mode == "1" {
            return candidate(true);
        }
        let base = candidate(false)?;
        if mode == "auto"
            && auto_tile(request.width, request.height, options.supersampling, base.admission.triangles)
            && let Ok(big) = candidate(true)
            && big.admission.estimated_total_bytes <= self.memory_limit_bytes().saturating_mul(3) / 4
        {
            return Ok(big);
        }
        Ok(base)
    }
}

// Keep the wider dense-CAD envelope within the tested 1080p to UHD range.
fn auto_tile(w: u32, h: u32, scale: u32, triangles: u64) -> bool {
    let dense = (1920..=3840).contains(&w) && (1080..=2160).contains(&h) && triangles <= 1_210_000;
    scale == 1 && w >= 512 && h >= 256 && (triangles <= 100_000 || dense)
}
#[test]
fn auto_tile_bounds() {
    assert!(auto_tile(3840, 2160, 1, 100_000));
    assert!(!auto_tile(3840, 2160, 2, 70_000));
    assert!(auto_tile(1920, 1080, 1, 1_204_109));
    assert!(auto_tile(3840, 2160, 1, 1_210_000));
    assert!(!auto_tile(3840, 2160, 1, 1_210_001));
    assert!(!auto_tile(3840, 2160, 2, 1_204_109));
    assert!(!auto_tile(1919, 1080, 1, 100_001));
    assert!(!auto_tile(1920, 1079, 1, 100_001));
    assert!(!auto_tile(7680, 4320, 1, 1_204_109));
    assert!(!auto_tile(3840, 128, 1, 1));
}
impl ImageExecutor for TiledExecutor {
    fn supports_surface_emission(&self) -> bool {
        true
    }
    fn supports_aging(&self) -> bool {
        true
    }
    fn supports_supersampling(&self) -> bool {
        true
    }
    fn supports_linear_exr(&self) -> bool {
        true
    }
    fn supports_glass_models(&self) -> bool {
        true
    }
    fn supports_subsurface(&self) -> bool {
        true
    }
    fn memory_limit_bytes(&self) -> u64 {
        self.base.memory_limit_bytes()
    }
    fn descriptor(&self) -> Result<ExecutorDescriptor> {
        let mut d = self.base.descriptor()?;
        d.limits =
            RenderLimits { max_dimension: 8192, max_pixels: solidcraft_render::job::MAX_OUTPUT_PIXELS, max_scratch_bytes: self.memory_limit_bytes() };
        d.profiles.retain(|p| p.mode == RenderMode::Final);
        for p in &mut d.profiles {
            p.features.retain(|f| *f != RenderFeature::Progressive);
        }
        d.scratch = ScratchLayout { sample_scale: 1, sample_bytes_per_pixel: 0, output_bytes_per_pixel: 4, encoding_bytes_per_pixel: 8 };
        Ok(d)
    }
    fn admit(&self, scene: &ProductScene, request: &ImageRequest, options: JobOptions) -> Result<Admission> {
        Ok(self.planned(scene, request, options)?.admission)
    }
    fn validate_prepared(&self, scene: &ProductScene, request: &ImageRequest, options: JobOptions, cancel: &CancelToken) -> Result<()> {
        let PlannedFilm { trace: FilmTrace { plan, options, .. }, tile, .. } = self.planned(scene, request, options)?;
        // Validate geometry under the already reserved work lease. Use full
        // sensor coverage for camera validation, not the tile aspect.
        let limits = self.base.admit(scene, &tile, options)?;
        if let Some(maps) = request.textures.as_deref() {
            let _ = textured::select_maps(
                &self.base.gpu,
                maps,
                scene,
                request.camera.target,
                options,
                self.base.workload.atlas_for(maps),
                self.base.gpu.recovers_scene(),
                Some(cancel),
            )?;
        }
        let (studio, sun, rgb) = benchmark_lighting(image_lighting_options(options, request), request.camera.target, &self.base.gpu)?;
        let [fw, fh] = plan.sampled_size();
        let _ = prepare_scene_geometry(
            scene,
            &tile,
            options,
            self.base.workload,
            limits.triangle_count() as usize,
            cancel,
            self.base.gpu.recovers_scene(),
            |glass| camera_window(&tile, options, &studio, sun, rgb, glass, [fw, fh, 0, 0]).map(|_| ()),
        )?;
        let _ = self.base.gpu.pack_studio(&studio, &surface_emission::resolve(scene, request)?).map_err(device_error)?;
        if let Some(hdr) = request.environment.as_deref() {
            let _ = hdr_environment::pack(hdr, cancel)?;
        }
        cancel.check()
    }
    fn begin(&self, scene: ProductScene, request: ImageRequest, options: JobOptions, cancel: CancelToken) -> Result<Box<dyn ImageWork>> {
        self.begin_inner(scene, request, options, cancel, false)
    }
}

impl TiledExecutor {
    pub(super) fn begin_progressive(
        &self,
        scene: ProductScene,
        request: ImageRequest,
        options: JobOptions,
        cancel: CancelToken,
    ) -> Result<Box<dyn ImageWork>> {
        self.begin_inner(scene, request, options, cancel, true)
    }

    fn begin_inner(
        &self,
        scene: ProductScene,
        request: ImageRequest,
        options: JobOptions,
        cancel: CancelToken,
        progressive: bool,
    ) -> Result<Box<dyn ImageWork>> {
        let batch_timing = super::batch_timing::Frame::configured(progressive);
        let diagnostic = !progressive && std::env::var_os("PENUMBRA_BENCH_DIAGNOSTICS").is_some();
        let start = diagnostic.then(std::time::Instant::now);
        let PlannedFilm { mut trace, tile, pipeline, admission } = self.planned(&scene, &request, options)?;
        cancel.check()?;
        trace.extra_rt =
            trace.extra_rt.map(|route| dispatch_film_rt(route, admission.estimated_total_bytes, |plan, film| plan.check_vram(&self.base.gpu, film)));
        let FilmTrace { plan, options: local_options, .. } = trace;
        let (run, studio, sun, rgb, glass) = prepare_run(&self.base, &scene, &request, &tile, trace, &cancel)?;
        drop(scene);
        let display = Presentation {
            exposure_ev: options.exposure_ev,
            tone_map: options.tone_map,
            background: request.background,
            transparent_background: request.transparent_background,
            ..Default::default()
        }
        .display(request.width, request.height)?;
        let mut band = Vec::new();
        reserve(&mut band, (plan.output[0] * plan.tile[1]) as usize)?;
        band.resize((plan.output[0] * plan.tile[1]) as usize, [0.; 4]);
        let exr = if options.linear_exr {
            let mut out = Vec::new();
            reserve(&mut out, solidcraft_render::job::linear_exr::encoded_limit(request.width, request.height)? as usize)?;
            Some(solidcraft_render::job::linear_exr::ExrScanlineWriter::new(out, request.width, request.height, cancel.clone())?)
        } else {
            None
        };
        let filter = if options.denoise {
            let mut raw = Vec::new();
            reserve(&mut raw, (request.width * request.height) as usize)?;
            Some(FilterState { pipes: run.display_filter().map_err(device_error)?, raw, row: 0 })
        } else {
            None
        };
        // Reserve required storage before the optional spare. Admission keeps
        // budgeting the whole RGBA image even when 32 rows suffice.
        let overlap_ready = pipeline && !progressive;
        let stream = stream_png(plan.output, options.samples, overlap_ready, std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_PNG_OVERLAP").as_deref());
        let mut rows = if stream { 32 } else { plan.output[1] };
        let mut rgba = Vec::new();
        let rgba_bytes = |rows: u32| (plan.output[0] * rows * 4) as usize;
        reserve(&mut rgba, rgba_bytes(rows))?;
        let spare = if overlap_ready {
            let mut spare = Vec::new();
            reserve(&mut spare, band.len()).ok().map(|()| {
                spare.resize(band.len(), [0.; 4]);
                spare
            })
        } else {
            None
        };
        let png = if stream && spare.is_some() { Some(PngTask::streaming(&request, cancel.clone())?) } else { None };
        if stream && spare.is_none() {
            rows = plan.output[1];
            reserve(&mut rgba, rgba_bytes(rows))?;
        }
        rgba.resize(rgba_bytes(rows), 0u8);
        let empty_rgba =
            if std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_EMPTY_MARGINS").is_some_and(|v| v == "1") { empty_pixel(display, &cancel)? } else { None };
        if diagnostic && empty_rgba.is_some() {
            eprintln!("PERF_ROUTE,empty_margins");
        }
        Ok(Box::new(TiledWork {
            filter,
            prepared_traversal: run.prepared_traversal,
            run: Some(run),
            studio,
            sun,
            rgb,
            glass,
            plan,
            request,
            tile,
            options: local_options,
            cancel,
            display,
            spare,
            pending: None,
            deferred: None,
            read_mode: if !progressive && pipeline && !self.base.gpu.recovers_scene() {
                match read_mode() {
                    None => 0,
                    Some(mode) => mode,
                }
            } else {
                0
            },
            band,
            output: BandOutput { rgba, exr, png, empty_rgba },
            exr_bytes: None,
            png: None,
            x: 0,
            y: 0,
            finished_tiles: 0,
            band_row: None,
            provisional: (progressive && local_options.samples > 3).then_some(Provisional::default()),
            preview: None,
            batch_timing,
            perf: start.map(|start| TiledPerf { preparation: start.elapsed(), ..Default::default() }),
        }))
    }
}

fn reserve<T>(v: &mut Vec<T>, n: usize) -> Result<()> {
    v.try_reserve_exact(n).map_err(|e| JobError::new(ErrorCode::AllocationFailed, e.to_string()))
}
fn merge_tile(plan: FilmPlan, x: u32, w: u32, h: u32, raw: &[[f32; 4]], band: &mut [[f32; 4]]) {
    let scale = plan.scale;
    let sw = (w * scale) as usize;
    for j in 0..h as usize {
        let start = j * plan.output[0] as usize + x as usize;
        let out = &mut band[start..start + w as usize];
        if scale == 1 {
            out.copy_from_slice(&raw[j * sw..(j + 1) * sw]);
        } else {
            for (i, p) in out.iter_mut().enumerate() {
                let top = j * 2 * sw + i * 2;
                let bottom = top + sw;
                *p = std::array::from_fn(|c| {
                    ((f64::from(raw[top][c]) + f64::from(raw[top + 1][c]) + f64::from(raw[bottom][c]) + f64::from(raw[bottom + 1][c])) * 0.25) as f32
                });
            }
        }
    }
}

#[derive(Default)]
struct Provisional {
    request: Option<ImageRequest>,
    checkpoint: Option<(u32, PngTask)>,
}

fn provisional_size(output: [u32; 2], capacity: u32) -> [u32; 2] {
    // Scale both dimensions by a common power of two; the camera uses the
    // original sensor aspect, including when integer dimensions round down.
    let [mut w, mut h] = output;
    while w * h > capacity {
        w = (w / 2).max(1);
        h = (h / 2).max(1);
    }
    [w, h]
}

/// Optional aggregate receipts for non-progressive tiled benchmarks.
#[derive(Default)]
struct TiledPerf {
    preparation: std::time::Duration,
    trace_wait: std::time::Duration,
    readback_merge: std::time::Duration,
    encoding: std::time::Duration,
    max_wait: std::time::Duration,
    batches: [u64; 4],
}
impl TiledPerf {
    fn emit(&self) {
        eprintln!(
            "PERF_TILED,{:.6},{:.6},{:.6},{:.6},{:.6},{},{},{},{}",
            self.preparation.as_secs_f64() * 1000.,
            self.trace_wait.as_secs_f64() * 1000.,
            self.readback_merge.as_secs_f64() * 1000.,
            self.encoding.as_secs_f64() * 1000.,
            self.max_wait.as_secs_f64() * 1000.,
            self.batches[0],
            self.batches[1],
            self.batches[2],
            self.batches[3]
        );
    }
}

fn read_mode() -> Option<u8> {
    static MODE: std::sync::OnceLock<Option<u8>> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("SOLIDCRAFT_EXPERIMENTAL_TILE_READ").as_deref() {
        Ok("3") => Some(3),
        Ok("2") => Some(2),
        Ok("1") => Some(1),
        Err(std::env::VarError::NotPresent) => None,
        _ => Some(0),
    })
}
fn overlap(plan: FilmPlan, samples: u32) -> bool {
    static ENABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    plan.scale == 1
        && (1920..=3840).contains(&plan.output[0])
        && plan.output[1] > plan.tile[1]
        && samples >= 4
        && *ENABLE.get_or_init(|| {
            std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_OVERLAP")
                .map_or_else(|| std::thread::available_parallelism().is_ok_and(|n| n.get() >= 8), |v| v == "1")
        })
}

// A spare is only allocated for non-progressive, unfiltered 1× jobs after
// the overlap and memory checks. Keep explicit experiments outside the
// measured envelope available without widening automatic admission.
fn stream_png([width, height]: [u32; 2], samples: u32, overlap_ready: bool, mode: Option<&std::ffi::OsStr>) -> bool {
    overlap_ready
        && match mode {
            Some(value) => value == "1",
            None => width == 1920 && (540..=1080).contains(&height) && (4..=8).contains(&samples),
        }
}

type CompletedBand = (BandOutput, Vec<[f32; 4]>, std::time::Duration);

#[derive(Default)]
struct BandOutput {
    empty_rgba: Option<[u8; 4]>,
    png: Option<PngTask>,
    rgba: Vec<u8>,
    exr: Option<solidcraft_render::job::linear_exr::ExrScanlineWriter<Vec<u8>>>,
}

pub(super) fn display_pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        let workers = std::thread::available_parallelism().ok()?.get().min(8);
        if workers < 2 || std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_DISPLAY_ROWS").is_some_and(|v| v != "1") {
            return None;
        }
        rayon::ThreadPoolBuilder::new().num_threads(workers).build().ok()
    })
    .as_ref()
}

// A zero-coverage pixel has no scene contribution. Ask the same presentation
// encoder for its exact bytes once, only when position cannot affect them.
fn empty_pixel(display: solidcraft_render::job::presentation::Display, cancel: &CancelToken) -> Result<Option<[u8; 4]>> {
    if display.backdrop.is_some() || !display.finishing.is_identity() {
        return Ok(None);
    }
    let mut pixel = [0; 4];
    display.encode_at(&[[0.0; 4]], &mut pixel, cancel, 0)?;
    Ok(Some(pixel))
}

fn encode_display_row(
    display: solidcraft_render::job::presentation::Display,
    empty: Option<[u8; 4]>,
    source: &[[f32; 4]],
    rgba: &mut [u8],
    cancel: &CancelToken,
    offset: usize,
) -> Result<()> {
    let Some(pixel) = empty else {
        return display.encode_at(source, rgba, cancel, offset);
    };
    cancel.check()?;
    let Some(start) = source.iter().position(|p| p[3] != 0.0) else {
        rgba.as_chunks_mut::<4>().0.fill(pixel);
        return Ok(());
    };
    let end = source.iter().rposition(|p| p[3] != 0.0).map_or(source.len(), |i| i + 1);
    rgba[..start * 4].as_chunks_mut::<4>().0.fill(pixel);
    rgba[end * 4..].as_chunks_mut::<4>().0.fill(pixel);
    display.encode_at(&source[start..end], &mut rgba[start * 4..end * 4], cancel, offset + start)
}

impl BandOutput {
    #[allow(clippy::too_many_arguments)]
    fn row(
        &mut self,
        band_pixels: &[[f32; 4]],
        y: u32,
        i: u32,
        h: u32,
        width: u32,
        display: solidcraft_render::job::presentation::Display,
        cancel_token: &CancelToken,
        diagnostic: bool,
    ) -> Result<()> {
        let row = (y + i) as usize;
        let empty = self.empty_rgba;
        // The parallel display pass produces at most 32 rows per group.
        let slot = if self.png.is_some() { i as usize % 32 } else { row };
        let w = width as usize;
        // Keep the host step and EXR stream at one row. Prepare up to
        // 32 display rows ahead, writing only disjoint output slices.
        let source = &band_pixels[i as usize * w..(i as usize + 1) * w];
        if w >= 1920
            && let Some(pool) = display_pool()
        {
            if i % 32 == 0 {
                use rayon::prelude::*;
                let count = (h - i).min(32) as usize;
                let band = &band_pixels[i as usize * w..(i as usize + count) * w];
                let out = &mut self.rgba[slot * w * 4..(slot + count) * w * 4];
                let cancel = cancel_token;
                pool.install(|| {
                    out.par_chunks_mut(w * 4)
                        .enumerate()
                        .try_for_each(|(j, dst)| encode_display_row(display, empty, &band[j * w..(j + 1) * w], dst, cancel, (row + j) * w))
                })?;
                if row == 0 && diagnostic {
                    eprintln!("PERF_ROUTE,display_rows");
                }
            }
        } else {
            encode_display_row(display, empty, source, &mut self.rgba[slot * w * 4..(slot + 1) * w * 4], cancel_token, row * w)?;
        }
        if let Some(exr) = &mut self.exr {
            exr.write_row(y + i, source)?;
        }
        if let Some(png) = &mut self.png {
            png.write_row(row, &self.rgba[slot * w * 4..(slot + 1) * w * 4])?;
            if row == 0 && diagnostic {
                eprintln!("PERF_ROUTE,png_overlap");
            }
        }
        Ok(())
    }
}

const BAND_ROWS: u32 = 96;
// The three 5x5 passes reach 2, 4 and 8 rows beyond their input.
const HALO: u32 = 2 + 4 + 8;
struct FilterState {
    pipes: core::DisplayFilter,
    raw: Vec<[f32; 4]>,
    row: u32,
}
struct TiledWork {
    filter: Option<FilterState>,
    prepared_traversal: PreparedTraversal,
    run: Option<Run>,
    studio: Studio,
    sun: V3,
    rgb: V3,
    glass: Vec<OpticalVolume>,
    plan: FilmPlan,
    request: ImageRequest,
    tile: ImageRequest,
    options: JobOptions,
    cancel: CancelToken,
    display: solidcraft_render::job::presentation::Display,
    band: Vec<[f32; 4]>,
    output: BandOutput,
    spare: Option<Vec<[f32; 4]>>,
    deferred: Option<super::core::TileRead>,
    read_mode: u8,
    pending: Option<std::thread::JoinHandle<Result<CompletedBand>>>,
    exr_bytes: Option<Vec<u8>>,
    png: Option<PngTask>,
    x: u32,
    y: u32,
    finished_tiles: u32,
    band_row: Option<u32>,
    provisional: Option<Provisional>,
    preview: Option<ImageWorkPreview>,
    batch_timing: Option<super::batch_timing::Frame>,
    perf: Option<TiledPerf>,
}
impl Drop for TiledWork {
    fn drop(&mut self) {
        if let Some(worker) = self.pending.take() {
            let _ = worker.join();
        }
    }
}

impl TiledWork {
    fn collect_band(&mut self) -> Result<()> {
        if let Some(worker) = self.pending.take() {
            let (output, spare, elapsed) = worker.join().map_err(|_| JobError::new(ErrorCode::Internal, "display worker panicked"))??;
            self.output = output;
            self.spare = Some(spare);
            if let Some(perf) = &mut self.perf {
                perf.encoding += elapsed;
            }
        }
        Ok(())
    }

    fn provisional_step(&mut self, units: usize) -> Result<()> {
        let mut state = self.provisional.take().ok_or_else(|| JobError::new(ErrorCode::Internal, "missing provisional render state"))?;
        let run = self.run.as_mut().ok_or_else(|| JobError::new(ErrorCode::Internal, "missing provisional tile run"))?;
        if let Some((sample, mut png)) = state.checkpoint.take() {
            match png.step(units)? {
                TaskPoll::Complete(png) => self.preview = Some(ImageWorkPreview { png, samples_per_pixel: sample }),
                TaskPoll::Pending(_) => state.checkpoint = Some((sample, png)),
            }
        } else {
            if state.request.is_none() {
                let mut request = self.request.clone();
                let [tw, th] = self.plan.sampled_tile_size();
                [request.width, request.height] = provisional_size(self.plan.output, tw * th);
                let [w, h] = [request.width, request.height];
                let camera =
                    camera_window_aspect(&request, self.options, &self.studio, self.sun, self.rgb, &self.glass, [w, h, 0, 0], self.plan.output)?;
                run.reset_tile(&camera, w * h).map_err(device_error)?;
                state.request = Some(request);
            }
            run.pass().map_err(device_error)?;
            if matches!(run.sample, 3 | 12) {
                let request = state.request.as_ref().ok_or_else(|| JobError::new(ErrorCode::Internal, "missing provisional checkpoint raster"))?;
                let raw = run.snapshot().map_err(device_error)?;
                state.checkpoint = Some((run.sample, encode_png(request, self.options, &raw, &self.cancel)?));
            }
        }
        let last = if self.options.samples > 12 { 12 } else { 3 };
        if state.checkpoint.is_none() && run.sample == last {
            let [w, h] = self.plan.tile;
            self.reset_tile(w, h)?;
        } else {
            self.provisional = Some(state);
        }
        Ok(())
    }

    fn trace_progress(&self, sample: u32) -> TaskPoll {
        TaskPoll::Pending(Progress {
            phase: Phase::Running,
            done: u64::from(self.finished_tiles) * u64::from(self.options.samples) + u64::from(sample),
            total: u64::from(self.plan.tile_count()) * u64::from(self.options.samples),
        })
    }
    fn reset_tile(&mut self, w: u32, h: u32) -> Result<()> {
        [self.tile.width, self.tile.height] = [w * self.plan.scale, h * self.plan.scale];
        let [fw, fh] = self.plan.sampled_size();
        let camera = camera_window(
            &self.tile,
            self.options,
            &self.studio,
            self.sun,
            self.rgb,
            &self.glass,
            [fw, fh, self.x * self.plan.scale, self.y * self.plan.scale],
        )?;
        self.run
            .as_mut()
            .ok_or_else(|| JobError::new(ErrorCode::Internal, "missing Penumbra tile run during reset"))?
            .reset_for_read(&camera, self.tile.width * self.tile.height, self.read_mode == 3 && self.deferred.is_some())
            .map_err(device_error)
    }
}
impl ImageWork for TiledWork {
    fn prepared_traversal(&self) -> Option<PreparedTraversal> {
        Some(self.prepared_traversal)
    }

    fn diagnostic_queue_empty(&self) -> Option<bool> {
        self.run.as_ref()?.diagnostic_queue_empty()
    }

    fn take_preview(&mut self) -> Option<ImageWorkPreview> {
        self.preview.take()
    }
    fn take_linear_exr(&mut self) -> Option<Vec<u8>> {
        self.exr_bytes.take()
    }
    fn step(&mut self, units: usize) -> Result<TaskPoll> {
        self.cancel.check()?;
        if self.provisional.is_some() {
            self.provisional_step(units)?;
            return Ok(self.trace_progress(0));
        }
        if let Some(png) = &mut self.png {
            let start = self.perf.as_ref().map(|_| std::time::Instant::now());
            let result = png.step(units)?;
            if let (Some(perf), Some(start)) = (&mut self.perf, start) {
                perf.encoding += start.elapsed();
            }
            if matches!(&result, TaskPoll::Complete(_))
                && let Some(perf) = self.perf.take()
            {
                perf.emit();
            }
            return Ok(result);
        }
        let [width, height] = self.plan.output;
        let [tw, th] = self.plan.tile;
        if self.y == height {
            if let Some(state) = self.filter.as_mut().filter(|s| s.row < height) {
                let start = state.row.saturating_sub(HALO);
                let end = (state.row + BAND_ROWS).min(height);
                let stop = (end + HALO).min(height);
                let mut window = self.request.clone();
                window.height = stop - start;
                let camera = camera_window(&window, self.options, &self.studio, self.sun, self.rgb, &self.glass, [width, height, 0, start])?;
                let run = self.run.as_ref().ok_or_else(|| device_error("missing Penumbra guide BVH"))?;
                let offset = |y: u32| (y * width) as usize;
                let out = run.filter_band(&state.pipes, &camera, width, &state.raw[offset(start)..offset(stop)]).map_err(device_error)?;
                self.display.encode_at(
                    &out[offset(state.row - start)..offset(end - start)],
                    &mut self.output.rgba[offset(state.row) * 4..offset(end) * 4],
                    &self.cancel,
                    offset(state.row),
                )?;
                state.row = end;
                return Ok(TaskPoll::Pending(Progress { phase: Phase::Encoding, done: u64::from(end), total: u64::from(height) }));
            }
            self.filter.take();
            let start = self.perf.as_ref().map(|_| std::time::Instant::now());
            if let Some(run) = self.run.take() {
                run.emit_gpu_profile();
            }
            self.band = Vec::new();
            if let Some(exr) = self.output.exr.take() {
                self.exr_bytes = Some(exr.finish()?);
            }
            self.png = Some(match self.output.png.take() {
                Some(stream) => stream,
                None => PngTask::new(&self.request, std::mem::take(&mut self.output.rgba), self.cancel.clone())?,
            });
            if let (Some(perf), Some(start)) = (&mut self.perf, start) {
                perf.encoding += start.elapsed();
            }
            return Ok(TaskPoll::Pending(Progress { phase: Phase::Encoding, done: 0, total: u64::from(height) }));
        }
        let h = th.min(height - self.y);
        if let Some(i) = self.band_row {
            let start = self.perf.as_ref().map(|_| std::time::Instant::now());
            if let Some(state) = self.filter.as_mut() {
                let w = width as usize;
                let source = &self.band[i as usize * w..(i as usize + 1) * w];
                state.raw.extend_from_slice(source);
                if let Some(exr) = &mut self.output.exr {
                    exr.write_row(self.y + i, source)?;
                }
            } else {
                self.output.row(&self.band, self.y, i, h, width, self.display, &self.cancel, self.perf.is_some())?;
            }
            if let (Some(perf), Some(start)) = (&mut self.perf, start) {
                perf.encoding += start.elapsed();
            }
            if i + 1 == h {
                self.y += h;
                self.x = 0;
                self.band_row = None;
                if self.y < height {
                    self.reset_tile(tw, th.min(height - self.y))?;
                }
            } else {
                self.band_row = Some(i + 1);
            }
            return Ok(self.trace_progress(0));
        }
        let run = self.run.as_mut().ok_or_else(|| JobError::new(ErrorCode::Internal, "missing Penumbra tile run during tracing"))?;
        if run.sample < self.options.samples {
            let start = self.perf.as_ref().map(|_| std::time::Instant::now());
            let before = run.sample;
            let mut timing =
                self.batch_timing.as_ref().map(|frame| frame.start(self.finished_tiles, before, self.read_mode, self.deferred.is_some()));
            run.pass_tile(self.options.samples, self.deferred.take(), timing.as_mut(), &mut self.band, width as usize).map_err(device_error)?;
            let wall = timing.as_ref().map(|t| t.elapsed());
            if let (Some(perf), Some(start)) = (&mut self.perf, start) {
                let elapsed = start.elapsed();
                perf.trace_wait += elapsed;
                perf.max_wait = perf.max_wait.max(elapsed);
                if let Some(slot) = run.sample.checked_sub(before).and_then(|n| n.checked_sub(1)).and_then(|n| perf.batches.get_mut(n as usize)) {
                    *slot += 1;
                }
            }
            let cancellation = self.cancel.check();
            if let (Some(timing), Some(wall)) = (timing, wall) {
                timing.emit(run.sample, wall);
            }
            cancellation?;
            let s = run.sample;
            return Ok(self.trace_progress(s));
        }
        let w = tw.min(width - self.x);
        let start = self.perf.as_ref().map(|_| std::time::Instant::now());
        if self.read_mode != 0 && self.x + w < width {
            if self.finished_tiles == 0 && self.perf.is_some() {
                eprintln!("PERF_ROUTE,tile_read,{}", self.read_mode);
            }
            self.deferred = Some(run.begin_read([self.x, self.y, w, 1], self.read_mode).map_err(device_error)?);
        } else if self.plan.scale == 1 {
            run.snapshot_to_band(self.x, self.y, w, &mut self.band, width as usize).map_err(device_error)?;
        } else {
            let raw = run.snapshot_in_tile(self.x, self.y, w, self.plan.scale).map_err(device_error)?;
            merge_tile(self.plan, self.x, w, h, &raw, &mut self.band);
        }
        if let (Some(perf), Some(start)) = (&mut self.perf, start) {
            perf.readback_merge += start.elapsed();
        }
        self.finished_tiles += 1;
        self.x += w;
        if self.x == width {
            self.collect_band()?;
            if self.y + h < height
                && let Some(spare) = self.spare.take()
            {
                let (tx, rx) = std::sync::mpsc::sync_channel::<(BandOutput, Vec<[f32; 4]>)>(1);
                let cancel = self.cancel.clone();
                let display = self.display;
                let diagnostic = self.perf.is_some();
                let y = self.y;
                let worker = std::thread::Builder::new().spawn(move || {
                    let (mut output, band) = rx.recv().map_err(|_| JobError::new(ErrorCode::Internal, "missing display band"))?;
                    let start = std::time::Instant::now();
                    for i in 0..h {
                        cancel.check()?;
                        output.row(&band, y, i, h, width, display, &cancel, diagnostic)?;
                    }
                    Ok((output, band, start.elapsed()))
                });
                let Ok(worker) = worker else {
                    self.band_row = Some(0);
                    return Ok(self.trace_progress(0));
                };
                self.pending = Some(worker);
                let band = std::mem::replace(&mut self.band, spare);
                tx.send((std::mem::take(&mut self.output), band)).map_err(|_| JobError::new(ErrorCode::Internal, "display worker disconnected"))?;
                if diagnostic && y == 0 {
                    eprintln!("PERF_ROUTE,overlap");
                }
                self.y += h;
                self.x = 0;
                self.reset_tile(tw, th.min(height - self.y))?;
            } else {
                self.band_row = Some(0);
            }
        } else {
            self.reset_tile(tw.min(width - self.x), h)?;
        }
        Ok(self.trace_progress(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_tile_setup_preserves_the_job_error() {
        let cancel = CancelToken::default();
        cancel.cancel();
        let error = cancel.check().unwrap_err();
        assert_eq!(run_setup_error(error.clone().into()), error);
        assert_eq!(run_setup_error("render cancelled".into()).code, ErrorCode::HostUnavailable);
    }

    #[test]
    fn empty_margins_match_full_presentation_with_partial_coverage_and_nonzero_offset() {
        let cancel = CancelToken::default();
        for transparent_background in [false, true] {
            let display =
                Presentation { background: [23, 127, 219], transparent_background, exposure_ev: 1.5, ..Default::default() }.display(9, 2).unwrap();
            let empty = empty_pixel(display, &cancel).unwrap();
            assert!(empty.is_some());
            for span in [0..0, 0..1, 0..9, 2..6, 8..9] {
                let mut row = [[0.0; 4]; 9];
                row[span].fill([0.2, 0.4, 3.0, 0.5]);
                if row[0][3] == 0.0 {
                    row[4] = [1.0, 2.0, 0.1, 0.0];
                }
                let mut reference = [0; 36];
                let mut actual = [13; 36];
                display.encode_at(&row, &mut reference, &cancel, 9).unwrap();
                encode_display_row(display, empty, &row, &mut actual, &cancel, 9).unwrap();
                assert_eq!(actual, reference);
            }
        }
    }

    #[test]
    fn empty_margins_respect_backdrops_finishing_and_cancellation() {
        let cancel = CancelToken::default();
        let mut display = Presentation::default().display(2, 1).unwrap();
        display.backdrop = Some(Default::default());
        assert_eq!(empty_pixel(display, &cancel).unwrap(), None);
        display.backdrop = None;
        display.finishing.vignette = 0.2;
        assert_eq!(empty_pixel(display, &cancel).unwrap(), None);
        display.finishing.vignette = 0.;
        let empty = empty_pixel(display, &cancel).unwrap();
        cancel.cancel();
        assert!(encode_display_row(display, empty, &[[0.; 4]; 2], &mut [0; 8], &cancel, 0).is_err());
    }

    #[test]
    fn png_overlap_requires_a_spare_and_stays_inside_the_measured_range() {
        for height in [540, 720, 1080] {
            for samples in [4, 6, 8] {
                assert!(stream_png([1920, height], samples, true, None));
            }
        }
        for (size, samples) in
            [([1280, 720], 4), ([1921, 1080], 4), ([1920, 539], 4), ([1920, 1081], 8), ([1920, 1080], 3), ([1920, 1080], 9), ([3840, 2160], 8)]
        {
            assert!(!stream_png(size, samples, true, None));
        }
        assert!(!stream_png([1920, 1080], 4, false, None));
    }

    #[test]
    fn png_overlap_override_never_bypasses_the_spare_reservation() {
        use std::ffi::OsStr;
        for value in ["0", "", "unexpected"] {
            assert!(!stream_png([1920, 1080], 8, true, Some(OsStr::new(value))));
        }
        let enabled = Some(OsStr::new("1"));
        assert!(stream_png([3840, 2160], 16, true, enabled));
        assert!(!stream_png([1920, 1080], 8, false, enabled));
    }

    #[test]
    fn uhd_8k_supersampling_is_real_and_bounded() {
        let p = FilmPlan::new(7680, 4320, 2).unwrap();
        assert_eq!(p.sampled_size(), [15360, 8640]);
        assert_eq!(p.sampled_tile_size(), [512, 256]);
        assert_eq!(p.tile_count(), 1020);
        assert!(p.scanline_band_bytes() <= 16 << 20);
    }

    #[test]
    fn provisional_raster_covers_whole_sensor_within_tile_allocation() {
        assert_eq!(provisional_size([7680, 4320], 131_072), [480, 270]);
        assert_eq!(provisional_size([3840, 2160], 32_768), [240, 135]);
        assert_eq!(provisional_size([1, 8192], 320), [1, 256]);
        assert_eq!(provisional_size([8, 8], 64), [8, 8]);
    }

    #[test]
    fn refuses_bad_output_scale_and_working_set() {
        for (w, h, s, t) in [
            (0, 1, 1, [1, 1]),
            (8193, 1, 1, [1, 1]),
            (8192, 8192, 1, [1, 1]),
            (1, 1, 3, [1, 1]),
            (8, 8, 2, [0, 8]),
            (7680, 4320, 2, [512, 512]),
            (1025, 1, 1, [1025, 1]),
        ] {
            assert!(FilmPlan::with_tile(w, h, s, t).is_err());
        }
        assert_eq!(FilmPlan::with_tile(1, 1, 2, [256, 128]).unwrap().sampled_tile_size(), [2, 2]);
    }
}
