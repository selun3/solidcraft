//! One Penumbra host selects its film layout before taking a work lease.
use super::*;

fn tiled_executor(gpu: Arc<Device>, layout: Arc<LayoutCache>) -> film::TiledExecutor {
    film::TiledExecutor::new(Executor { gpu, caustic: None, workload: Workload::TiledFinal, brush: Vec::new(), layout: Some((layout, true)) })
}

pub fn automatic_host() -> Result<ImageHost> {
    Ok(automatic_host_layout_diagnostics()?.0)
}

/// Native acceptance/test constructor for the production automatic route.
#[doc(hidden)]
pub fn automatic_host_layout_diagnostics() -> Result<(ImageHost, Arc<LayoutCache>)> {
    open_automatic_host(false, true)
}

/// Strict automatic-layout qualification retains the original refusal contract.
#[doc(hidden)]
pub fn strict_automatic_host() -> Result<ImageHost> {
    Ok(open_automatic_host(false, false)?.0)
}

/// Explicit native finite-light qualification; the ordinary sampler stays unchanged.
#[doc(hidden)]
pub fn light_tree_qualification_host() -> Result<ImageHost> {
    Ok(open_automatic_host(true, false)?.0)
}

fn open_automatic_host(light_tree: bool, recover: bool) -> Result<(ImageHost, Arc<LayoutCache>)> {
    let gpu = Device::open_tiled_final().or_else(|_| Device::open_normal()).map_err(device_error)?;
    automatic_device(gpu, light_tree, recover)
}

/// Headless final renders exclude software adapters, even under auto policy.
pub fn final_host() -> Result<ImageHost> {
    headless_host(false)
}

/// Headless desktop optics with the same hardware-only selection as strict Final.
pub fn desktop_optics_host() -> Result<ImageHost> {
    headless_host(true)
}

fn headless_host(recover: bool) -> Result<ImageHost> {
    let policy = crate::env::policy().map_err(device_error)?;
    let (adapter, _) = solidcraft_viewport_gpu::select::pick_path(policy, |info| info.device_type != wgpu::DeviceType::Cpu)
        .ok_or_else(|| device_error("Penumbra requires an available Vulkan or Metal GPU"))?;
    host_on_adapter(&adapter, recover, Origin::Headless)
}

/// Keep the viewport adapter identity, but use an independent Penumbra device.
/// A smaller storage envelope is still the same compute integrator.
pub fn final_host_on_adapter(adapter: &wgpu::Adapter) -> Result<ImageHost> {
    host_on_adapter(adapter, false, Origin::Viewport)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    Headless,
    Viewport,
}

// The viewport already requested a device. A failed request also consumes
// a handle under the WebGPU contract. With Vulkan PCI identity and a fresh
// listing per pick_path call, use a separate handle for each new request.
// DEBUG shares a listing for loader safety (#18368). Keep the existing
// native path there and where physical identity cannot be established.
fn open_final<A, T>(
    original: &A,
    origin: Origin,
    info: &wgpu::AdapterInfo,
    flags: wgpu::InstanceFlags,
    mut select: impl FnMut() -> Option<(A, wgpu::AdapterInfo)>,
    mut open: impl FnMut(&A, bool) -> Result<T>,
) -> Result<T> {
    let fresh = info.backend == wgpu::Backend::Vulkan && !info.device_pci_bus_id.is_empty() && !flags.contains(wgpu::InstanceFlags::DEBUG);
    let mut next = || {
        let (candidate, current) = select().ok_or_else(|| device_error("Penumbra adapter no longer available"))?;
        if current != *info {
            return Err(device_error("Penumbra adapter identity changed"));
        }
        Ok(candidate)
    };
    let first = (fresh && origin == Origin::Viewport).then(&mut next).transpose()?;
    open(first.as_ref().unwrap_or(original), true).or_else(|_| {
        let retry = fresh.then(next).transpose()?;
        open(retry.as_ref().unwrap_or(original), false)
    })
}

fn host_on_adapter(adapter: &wgpu::Adapter, recover: bool, origin: Origin) -> Result<ImageHost> {
    let info = adapter.get_info();
    let policy = crate::env::policy().map_err(device_error)?;
    if !matches!(info.backend, wgpu::Backend::Vulkan | wgpu::Backend::Metal)
        || !policy.admits(solidcraft_viewport_gpu::select::tier_of(info.device_type))
        || info.device_type == wgpu::DeviceType::Cpu
    {
        return Err(device_error("Penumbra requires an allowed Vulkan or Metal GPU"));
    }
    let flags = wgpu::InstanceDescriptor::new_without_display_handle_from_env().flags;
    let select = || {
        let (candidate, _) = solidcraft_viewport_gpu::select::pick_path(policy, |current| current == &info)?;
        let current = candidate.get_info();
        Some((candidate, current))
    };
    let gpu = open_final(adapter, origin, &info, flags, select, |handle, tiled| Device::open_adapter(handle, 8, 6, tiled).map_err(device_error))?;
    Ok(automatic_device(gpu, false, recover)?.0)
}

fn automatic_device(gpu: Device, light_tree: bool, recover: bool) -> Result<(ImageHost, Arc<LayoutCache>)> {
    let gpu = if light_tree { gpu.with_light_tree() } else { gpu };
    let gpu = Arc::new(if recover { gpu.with_scene_recovery() } else { gpu });
    let layout = Arc::new(LayoutCache::default());
    let whole = Executor { gpu: gpu.clone(), caustic: None, workload: Workload::Standard, brush: Vec::new(), layout: Some((layout.clone(), true)) };
    let certified = recover.then(|| tiled_executor(Arc::new(gpu.strict_view()), Arc::new(LayoutCache::default())));
    let host = ImageHost::with_executor(Arc::new(Automatic { whole, tiled: tiled_executor(gpu, layout.clone()), certified }))?;
    Ok((host, layout))
}

struct Automatic {
    whole: Executor,
    tiled: film::TiledExecutor,
    certified: Option<film::TiledExecutor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Film {
    Whole,
    Tiled,
}

fn select<T>(scale: u32, whole: impl FnOnce() -> Result<T>, tiled: impl FnOnce() -> Result<T>) -> Result<(Film, T)> {
    match scale {
        2 => return tiled().map(|plan| (Film::Tiled, plan)),
        1 => {}
        _ => return Err(invalid("Penumbra requires supersampling 1 or 2")),
    }
    match whole() {
        Ok(plan) => Ok((Film::Whole, plan)),
        Err(error) if error.code == ErrorCode::LimitExceeded => tiled().map(|plan| (Film::Tiled, plan)),
        Err(error) => Err(error),
    }
}

// A small image can still contain a retained shell larger than the
// whole-film certificate. Select the bounded tiled proof before admission.
// No geometry is accepted here and no InvalidScene error is retried.
fn needs_tiled_shell(faces: usize) -> bool {
    (closed_mesh::MAX_FACES + 1..=closed_mesh::AUDIT_MAX_FACES).contains(&faces)
}

impl Automatic {
    fn tiled_for(&self, options: JobOptions) -> &film::TiledExecutor {
        if options.nested_media { self.certified.as_ref().unwrap_or(&self.tiled) } else { &self.tiled }
    }

    fn plan(&self, scene: &ProductScene, request: &ImageRequest, options: JobOptions) -> Result<(Film, Admission)> {
        // An explicit certificate rules out sheet fallback, even in the desktop host.
        if options.nested_media {
            return self.tiled_for(options).admit(scene, request, options).map(|admission| (Film::Tiled, admission));
        }
        if options.denoise {
            return self.tiled.admit(scene, request, options).map(|admission| (Film::Tiled, admission));
        }
        // The whole-film profile only admits one retained optical mesh.
        // Route potentially nested meshes to the existing bounded tiled proof.
        let nested_meshes = (self.whole.gpu.recovers_scene() || strict_mesh_containment())
            && scene.meshes.iter().filter(|b| nested_mesh_material(b)).take(2).count() == 2;
        if scene.has_transmission()
            && (nested_meshes
                || scene.meshes.iter().any(|b| needs_tiled_shell(b.mesh.triangle_count()) && nested_mesh_material(b))
                || request.camera.fov <= 0.0
                || scene_uses_subsurface(scene)
                || scene
                    .meshes
                    .iter()
                    .any(|b| b.mesh.triangle_count() > 12 && b.transmission.and_then(|t| t.model()).is_some_and(|m| m.roughness > 0.0))
                || (self.whole.gpu.recovers_scene() && scene.meshes.iter().filter(|b| b.transmission.is_some()).count() > NORMAL_OPTICAL_VOLUME_CAP))
        {
            return self.tiled.admit(scene, request, options).map(|admission| (Film::Tiled, admission));
        }
        select(options.supersampling, || self.whole.admit(scene, request, options), || self.tiled.admit(scene, request, options))
    }
}

/// Resolve against the tiled output envelope: a whole-film estimate here
/// would reject jobs before plan/admit can select a bounded tile layout.
fn automatic_descriptor(mut tiled: ExecutorDescriptor, whole: ExecutorDescriptor) -> ExecutorDescriptor {
    tiled.profiles.extend(whole.profiles.into_iter().filter(|p| p.mode == RenderMode::Preview));
    for profile in &mut tiled.profiles {
        if !profile.features.contains(&RenderFeature::Progressive) {
            profile.features.push(RenderFeature::Progressive);
        }
    }
    tiled
}

impl ImageExecutor for Automatic {
    fn descriptor(&self) -> Result<ExecutorDescriptor> {
        Ok(automatic_descriptor(self.tiled.descriptor()?, self.whole.descriptor()?))
    }
    fn supports_surface_emission(&self) -> bool {
        true
    }
    fn supports_shadow_catcher(&self) -> bool {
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
    fn supports_nested_media(&self) -> bool {
        true
    }
    fn supports_subsurface(&self) -> bool {
        true
    }
    fn memory_limit_bytes(&self) -> u64 {
        self.tiled.memory_limit_bytes()
    }
    fn preview_max_pixels(&self) -> Option<u64> {
        Some(LIMITS.max_pixels)
    }
    fn preview_samples(&self, o: JobOptions) -> Option<u32> {
        self.whole.preview_samples(o)
    }
    fn sparse_preview_passes(&self, o: JobOptions) -> Option<[u32; 2]> {
        self.whole.sparse_preview_passes(o)
    }
    fn preview_unavailable_reason(&self, o: JobOptions) -> Option<&'static str> {
        self.whole.preview_unavailable_reason(o)
    }
    fn admit(&self, scene: &ProductScene, request: &ImageRequest, options: JobOptions) -> Result<Admission> {
        self.plan(scene, request, options).map(|(_, admission)| admission)
    }
    fn validate_prepared(&self, scene: &ProductScene, request: &ImageRequest, options: JobOptions, cancel: &CancelToken) -> Result<()> {
        cancel.check()?;
        match self.plan(scene, request, options)?.0 {
            Film::Whole => self.whole.validate_prepared(scene, request, options, cancel),
            Film::Tiled => self.tiled_for(options).validate_prepared(scene, request, options, cancel),
        }
    }
    fn begin(&self, scene: ProductScene, request: ImageRequest, options: JobOptions, cancel: CancelToken) -> Result<Box<dyn ImageWork>> {
        cancel.check()?;
        let layout = self.plan(&scene, &request, options)?.0;
        let info = &self.whole.gpu.info;
        log::info!("engine=Penumbra executor={EXECUTOR_ID} gpu={:?} backend={:?} layout={layout:?} traversal=compute-bvh", info.name, info.backend);
        match layout {
            Film::Whole => self.whole.begin(scene, request, options, cancel),
            Film::Tiled => self.tiled_for(options).begin_progressive(scene, request, options, cancel),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn vulkan_info() -> wgpu::AdapterInfo {
        let mut info = wgpu::AdapterInfo::new(wgpu::DeviceType::DiscreteGpu, wgpu::Backend::Vulkan);
        info.device_pci_bus_id = "0000:03:00.0".into();
        info
    }

    #[test]
    fn final_open_consumes_each_identified_handle_once() {
        let info = vulkan_info();
        for (origin, first) in [(Origin::Viewport, 1), (Origin::Headless, 0)] {
            let mut candidates = (1..).map(|id| (id, info.clone()));
            let mut attempts = Vec::new();
            let open = |&handle: &u32, tiled| {
                attempts.push((handle, tiled));
                if tiled { Err(device_error("refused")) } else { Ok(handle) }
            };
            let result = open_final(&0, origin, &info, wgpu::InstanceFlags::empty(), || candidates.next(), open);
            assert_eq!(result.unwrap(), first + 1);
            assert_eq!(attempts, [(first, true), (first + 1, false)]);
        }
    }

    #[test]
    fn final_open_skips_retry_after_success_or_failed_selection() {
        let info = vulkan_info();
        let flags = wgpu::InstanceFlags::empty();
        let result = open_final(&0, Origin::Headless, &info, flags, || panic!("unexpected listing"), |&id, tiled| Ok((id, tiled)));
        assert_eq!(result.unwrap(), (0, true));
        let mut calls = 0;
        let result = open_final(
            &0,
            Origin::Viewport,
            &info,
            flags,
            || {
                calls += 1;
                None
            },
            |_, _| -> Result<()> { panic!("viewport handle reused") },
        );
        assert_eq!(result.unwrap_err().code, ErrorCode::HostUnavailable);
        assert_eq!(calls, 1);
    }

    #[test]
    fn final_open_rejects_disappeared_or_changed_adapter() {
        let info = vulkan_info();
        for pci in ["0001:03:00.0", "0000:04:00.0", "0000:03:01.0", "0000:03:00.1", "0000:03:00.0", ""] {
            let mut other = info.clone();
            other.device_pci_bus_id = pci.into();
            if pci == info.device_pci_bus_id {
                other.driver_info.push_str(" changed");
            }
            let select = || (!pci.is_empty()).then(|| (1, other.clone()));
            let result = open_final(&0, Origin::Headless, &info, wgpu::InstanceFlags::empty(), select, |&id, tiled| {
                assert_eq!((id, tiled), (0, true));
                Err::<(), _>(device_error("refused"))
            });
            assert_eq!(result.unwrap_err().code, ErrorCode::HostUnavailable);
        }
    }

    #[test]
    fn final_open_preserves_cached_or_unidentified_native_route() {
        let info = vulkan_info();
        let mut missing = info.clone();
        missing.device_pci_bus_id.clear();
        let mut metal = info.clone();
        metal.backend = wgpu::Backend::Metal;
        let plain = wgpu::InstanceFlags::empty();
        for (original, flags) in [(info, wgpu::InstanceFlags::DEBUG), (missing, plain), (metal, plain)] {
            let result = open_final(&0, Origin::Viewport, &original, flags, || panic!("must not enumerate"), |&id, tiled| Ok((id, tiled)));
            assert_eq!(result.unwrap(), (0, true));
        }
    }

    #[test]
    fn retained_shell_capacity_is_independent_of_film_size() {
        assert!(!needs_tiled_shell(12));
        assert!(!needs_tiled_shell(closed_mesh::MAX_FACES));
        assert!(needs_tiled_shell(closed_mesh::MAX_FACES + 1));
        assert!(needs_tiled_shell(closed_mesh::AUDIT_MAX_FACES));
        assert!(!needs_tiled_shell(closed_mesh::AUDIT_MAX_FACES + 1));
    }

    #[test]
    fn automatic_final_resolver_keeps_the_tiled_output_envelope() {
        use solidcraft_render::{BackendDescriptor, BackendId, RenderRequest, resolve_request};
        let profile = |mode| RenderProfile { mode, operation: RenderOperation::Image, formats: vec![RenderFormat::Png], features: vec![] };
        let tiled = ExecutorDescriptor {
            id: ExecutorId::new(EXECUTOR_ID).unwrap(),
            availability: Availability::Available,
            profiles: vec![profile(RenderMode::Final)],
            limits: RenderLimits {
                max_dimension: 8192,
                max_pixels: solidcraft_render::job::MAX_OUTPUT_PIXELS,
                max_scratch_bytes: film::TILED_HOST_POOL_CEILING,
            },
            scratch: ScratchLayout { sample_scale: 1, sample_bytes_per_pixel: 0, output_bytes_per_pixel: 4, encoding_bytes_per_pixel: 8 },
        };
        let mut whole = tiled.clone();
        whole.profiles = vec![profile(RenderMode::Preview), profile(RenderMode::Final)];
        whole.scratch = ScratchLayout { sample_scale: 1, sample_bytes_per_pixel: 192, output_bytes_per_pixel: 20, encoding_bytes_per_pixel: 24 };
        let descriptor = automatic_descriptor(tiled, whole);
        assert_eq!(descriptor.profiles.len(), 2);
        let backend = [BackendDescriptor {
            id: BackendId::new("builtin").unwrap(),
            label: "Builtin".into(),
            availability: Availability::Available,
            executors: vec![descriptor],
        }];
        let mut request = RenderRequest {
            backend: None,
            mode: RenderMode::Final,
            operation: RenderOperation::Image,
            width: 3840,
            height: 2160,
            format: Some(RenderFormat::Png),
            features: vec![RenderFeature::Progressive],
            policy: Default::default(),
        };
        assert_eq!(resolve_request(&backend, &request).unwrap().estimated_scratch_bytes, 3840 * 2160 * 12);
        (request.width, request.height) = (7680, 4320);
        assert!(resolve_request(&backend, &request).is_ok());
        request.width = 8193;
        assert!(resolve_request(&backend, &request).is_err());
    }

    #[test]
    fn only_a_capacity_refusal_reroutes_or_explicit_two_x() {
        assert_eq!(select(1, || Ok(1), || panic!("unneeded tiles")).unwrap(), (Film::Whole, 1));
        assert_eq!(select(2, || panic!("2x on the whole film is unsupported"), || Ok(2)).unwrap(), (Film::Tiled, 2));
        let capacity = JobError::new(ErrorCode::LimitExceeded, "capacity");
        assert_eq!(select(1, || Err(capacity), || Ok(2)).unwrap(), (Film::Tiled, 2));
        for code in [ErrorCode::InvalidRequest, ErrorCode::InvalidScene, ErrorCode::Cancelled, ErrorCode::HostUnavailable] {
            let error = JobError::new(code, "must preserve explicit failure");
            assert_eq!(select(1, || Err(error.clone()), || -> Result<u32> { panic!("no silent feature fallback") }).unwrap_err(), error);
        }
    }
}
