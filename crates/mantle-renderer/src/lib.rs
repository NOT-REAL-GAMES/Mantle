//! Bounded, ordered wgpu page painter (Metal on Apple, Vulkan on Linux). The C
//! ABI is a trusted native boundary; see apple/Shared/MantleRenderer.h for
//! ownership and thread requirements. Linux windows use the Rust-only
//! mantle_renderer_create_window entry point.
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CString, c_char, c_void};
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;
use wgpu::util::DeviceExt;

const MAX_COMMANDS: usize = 65_536;
const MAX_TEXTURE_BYTES: usize = 64 * 1024 * 1024;
const MAX_COVERAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_TEXTURES: usize = 4096;
const MAX_SIDE: u32 = 8192;
const MAX_FRAME_PIXELS: u64 = 16 * 1024 * 1024;
// Metal uses latency + 1 drawables. On the physical ProMotion iPhone, two
// drawables stall nextDrawable and halve 120 Hz callback delivery. Three allow
// presentation and rendering to overlap; desktop policy remains unchanged.
// Linux presents through Vulkan swapchains, where 2 is wgpu's desktop default.
const SURFACE_FRAME_LATENCY: u32 = if cfg!(target_os = "macos") { 1 } else { 2 };
const COMMAND_BYTES: u64 = 96;
const MAX_OUTLINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_OUTLINE_SEGMENTS: usize = 2048;
const MAX_OUTLINES: usize = 4096;
const OUTLINE_BANDS: usize = 32;
// Bounds the base fragment/edge scan. Edge pixels add at most 16 winding scans.
const MAX_OUTLINE_PIXEL_EDGES: f64 = 64. * 1024. * 1024.;
#[cfg(target_os = "linux")]
const BACKEND: &str = "Vulkan";
#[cfg(not(target_os = "linux"))]
const BACKEND: &str = "Metal";
#[cfg(target_os = "linux")]
const BACKENDS: wgpu::Backends = wgpu::Backends::VULKAN;
#[cfg(not(target_os = "linux"))]
const BACKENDS: wgpu::Backends = wgpu::Backends::METAL;

/// Adapter choice. Apple keeps its low-power policy. On Linux, `LowPower` can
/// pick an integrated or software adapter whose dmabuf buffers a Wayland
/// compositor cannot import, so let wgpu (or `WGPU_POWER_PREF`) decide.
#[cfg(target_os = "linux")]
fn power_preference() -> wgpu::PowerPreference {
    wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::None)
}
#[cfg(not(target_os = "linux"))]
fn power_preference() -> wgpu::PowerPreference {
    wgpu::PowerPreference::LowPower
}

/// Linux honours `WGPU_BACKEND`; otherwise the platform default applies.
#[cfg(target_os = "linux")]
fn backends() -> wgpu::Backends {
    wgpu::Backends::from_env().unwrap_or(BACKENDS)
}
#[cfg(not(target_os = "linux"))]
fn backends() -> wgpu::Backends {
    BACKENDS
}

/// Linux opaque windows prefer `Opaque` composition when the surface offers
/// it, so Wayland does not negotiate premultiplied/postmultiplied dmabufs that
/// some drivers fail to import. Other platforms keep wgpu's `Auto`.
fn surface_alpha_mode(
    surface: &wgpu::Surface<'_>,
    adapter: &wgpu::Adapter,
) -> wgpu::CompositeAlphaMode {
    if cfg!(target_os = "linux")
        && surface
            .get_capabilities(adapter)
            .alpha_modes
            .contains(&wgpu::CompositeAlphaMode::Opaque)
    {
        wgpu::CompositeAlphaMode::Opaque
    } else {
        wgpu::CompositeAlphaMode::Auto
    }
}

/// Where presented frames go. Headless renders into an offscreen texture.
#[derive(Clone, Copy)]
enum SurfaceSource {
    Headless,
    /// A caller-retained CAMetalLayer (Apple hosts).
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    Layer(*mut c_void),
    /// Caller-retained Wayland/X11 display and window handles (Linux hosts).
    #[cfg(target_os = "linux")]
    Window(
        raw_window_handle::RawDisplayHandle,
        raw_window_handle::RawWindowHandle,
    ),
}
impl SurfaceSource {
    fn from_layer(layer: *mut c_void) -> Self {
        if layer.is_null() {
            Self::Headless
        } else {
            Self::Layer(layer)
        }
    }
    fn is_headless(self) -> bool {
        matches!(self, Self::Headless)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MantleGpuRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MantleGpuColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MantleGpuCommand {
    pub rect: MantleGpuRect,
    pub clip: MantleGpuRect,
    pub color: MantleGpuColor,
    pub border_color: MantleGpuColor,
    pub border_width: f32,
    pub radius: f32,
    pub texture: u64,
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
    pub kind: u32,
}
impl MantleGpuRect {
    fn array(self) -> [f32; 4] {
        [self.x, self.y, self.width, self.height]
    }
}
impl MantleGpuColor {
    fn array(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }
}

struct ThreadWake(std::thread::Thread);
impl Wake for ThreadWake {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}
fn block_on<T>(future: impl Future<Output = T>) -> T {
    let waker = Waker::from(Arc::new(ThreadWake(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => return value,
            Poll::Pending => std::thread::park(),
        }
    }
}

struct Resource {
    _texture: wgpu::Texture,
    bind: wgpu::BindGroup,
    width: u32,
    height: u32,
    kind: u32,
    bytes: Vec<u8>,
}
struct Outline {
    _buffer: wgpu::Buffer,
    bind: wgpu::BindGroup,
    segments: Vec<f32>,
    gpu_bytes: usize,
}
struct Renderer {
    instance: wgpu::Instance,
    surface: Option<wgpu::Surface<'static>>,
    source: SurfaceSource,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface_format: wgpu::TextureFormat,
    surface_alpha_mode: wgpu::CompositeAlphaMode,
    configured: (u32, u32),
    pipeline: wgpu::RenderPipeline,
    capture_pipeline: Option<wgpu::RenderPipeline>,
    texture_layout: wgpu::BindGroupLayout,
    outline_layout: wgpu::BindGroupLayout,
    data_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    storage: wgpu::Buffer,
    storage_size: u64,
    data_bind: wgpu::BindGroup,
    dummy: Resource,
    dummy_outline: Outline,
    outlines: HashMap<u64, Outline>,
    outline_buffer_bytes: usize,
    outline_upload_bytes: usize,
    resources: HashMap<u64, Resource>,
    commands: Vec<MantleGpuCommand>,
    viewport: [f32; 4],
    scale: f32,
    pixels: (u32, u32),
    headless: Option<wgpu::Texture>,
    faults: Arc<Mutex<Option<String>>>,
    lost: Arc<Mutex<Option<String>>>,
    error: String,
    fatal: Option<String>,
    submissions: u64,
    draw_calls: u64,
    reconstructs: u32,
    capture_peak_bytes: u64,
    frame_pending: bool,
    unchanged_skips: u64,
}

/// Request the features this painter uses, rather than the desktop WebGPU
/// default of 16 varyings. The pinned Metal backend exposes 15 on iOS, while
/// quad.wgsl only uses document coordinates, UVs and a flat command index.
fn renderer_limits(available: &wgpu::Limits) -> Result<wgpu::Limits, String> {
    let required = wgpu::Limits {
        max_texture_dimension_2d: MAX_SIDE,
        max_inter_stage_shader_variables: 3,
        ..wgpu::Limits::downlevel_defaults()
    };
    let mut failure = None;
    required.check_limits_with_fail_fn(available, true, |name, requested, supported| {
        failure = Some(format!(
            "{BACKEND} renderer requires {name}={requested}; adapter supports {supported}"
        ));
    });
    if let Some(failure) = failure {
        return Err(failure);
    }
    Ok(required)
}

fn create_surface(
    instance: &wgpu::Instance,
    source: SurfaceSource,
) -> Result<Option<wgpu::Surface<'static>>, String> {
    match source {
        SurfaceSource::Headless => Ok(None),
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        // SAFETY: the trusted caller guarantees a live CAMetalLayer through destruction.
        SurfaceSource::Layer(layer) => unsafe {
            instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer))
                .map(Some)
                .map_err(|e| e.to_string())
        },
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        SurfaceSource::Layer(_) => {
            let _ = instance;
            Err("CAMetalLayer rendering requires macOS or iOS".into())
        }
        #[cfg(target_os = "linux")]
        // SAFETY: the trusted caller keeps the display and window alive until destruction.
        SurfaceSource::Window(display, window) => unsafe {
            instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(display),
                    raw_window_handle: window,
                })
                .map(Some)
                .map_err(|e| e.to_string())
        },
    }
}
impl Renderer {
    fn new(source: SurfaceSource) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: backends(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let surface = create_surface(&instance, source)?;
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: power_preference(),
            compatible_surface: surface.as_ref(),
            force_fallback_adapter: false,
        }))
        .map_err(|e| format!("{BACKEND} adapter: {e}"))?;
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Mantle page renderer"),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            required_limits: renderer_limits(&adapter.limits())?,
            ..Default::default()
        }))
        .map_err(|e| format!("{BACKEND} device: {e}"))?;
        let faults = Arc::new(Mutex::new(None));
        let fault_sink = faults.clone();
        device.on_uncaptured_error(Arc::new(move |e| {
            *fault_sink.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(format!("GPU validation: {e}"));
        }));
        let lost = Arc::new(Mutex::new(None));
        let lost_sink = lost.clone();
        device.set_device_lost_callback(move |reason, message| {
            *lost_sink.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(format!("GPU device lost ({reason:?}): {message}"));
        });
        let surface_alpha_mode = surface
            .as_ref()
            .map_or(wgpu::CompositeAlphaMode::Auto, |surface| {
                surface_alpha_mode(surface, &adapter)
            });
        let surface_format = if let Some(surface) = &surface {
            surface
                .get_capabilities(&adapter)
                .formats
                .into_iter()
                .find(|f| {
                    matches!(
                        f,
                        wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Rgba8UnormSrgb
                    )
                })
                .ok_or_else(|| format!("{BACKEND} surface does not support an sRGB format"))?
        } else {
            wgpu::TextureFormat::Rgba8UnormSrgb
        };
        let data_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Mantle commands layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Mantle texture layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let outline_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Mantle outline layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Mantle linear sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Mantle ordered quad shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("quad.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Mantle pipeline layout"),
            bind_group_layouts: &[
                Some(&data_layout),
                Some(&texture_layout),
                Some(&outline_layout),
            ],
            immediate_size: 0,
        });
        let pipeline = Self::pipeline(&device, &layout, &shader, surface_format);
        let capture_pipeline = None;
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Mantle viewport"),
            contents: bytemuck::cast_slice(&[1f32, 1., 0., 0.]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let storage_size = COMMAND_BYTES;
        let storage = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Mantle command buffer"),
            size: storage_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let data_bind = Self::data_bind(&device, &data_layout, &uniform, &storage);
        let dummy = Self::resource(
            &device,
            &queue,
            &texture_layout,
            &sampler,
            1,
            1,
            1,
            vec![255],
        );
        let dummy_outline = Self::outline(
            &device,
            &outline_layout,
            vec![0.; 4],
            Self::pack_outline(&[0.; 4]),
        );
        let renderer = Self {
            instance,
            surface,
            source,
            adapter,
            device,
            queue,
            surface_format,
            surface_alpha_mode,
            configured: (0, 0),
            pipeline,
            capture_pipeline,
            texture_layout,
            outline_layout,
            data_layout,
            sampler,
            uniform,
            storage,
            storage_size,
            data_bind,
            dummy,
            dummy_outline,
            outlines: HashMap::new(),
            outline_upload_bytes: 0,
            outline_buffer_bytes: 0,
            resources: HashMap::new(),
            commands: Vec::new(),
            viewport: [1., 1., 0., 0.],
            scale: 1.,
            pixels: (0, 0),
            headless: None,
            faults,
            lost,
            error: String::new(),
            fatal: None,
            submissions: 0,
            draw_calls: 0,
            reconstructs: 0,
            capture_peak_bytes: 0,
            frame_pending: true,
            unchanged_skips: 0,
        };
        renderer.check_fault()?;
        Ok(renderer)
    }
    fn pipeline(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        shader: &wgpu::ShaderModule,
        format: wgpu::TextureFormat,
    ) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Mantle ordered premultiplied quads"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }
    fn data_bind(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        storage: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Mantle command bindings"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: storage.as_entire_binding(),
                },
            ],
        })
    }
    #[allow(clippy::too_many_arguments)]
    fn resource(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        width: u32,
        height: u32,
        kind: u32,
        bytes: Vec<u8>,
    ) -> Resource {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Mantle image/glyph texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if kind == 1 {
                wgpu::TextureFormat::R8Unorm
            } else {
                wgpu::TextureFormat::Rgba8UnormSrgb
            },
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * if kind == 1 { 1 } else { 4 }),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let view = texture.create_view(&Default::default());
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Mantle texture bindings"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        Resource {
            _texture: texture,
            bind,
            width,
            height,
            kind,
            bytes,
        }
    }
    fn valid_outline_segments(segments: &[f32]) -> bool {
        !segments.is_empty()
            && segments.len().is_multiple_of(4)
            && segments.len() / 4 <= MAX_OUTLINE_SEGMENTS
            && segments
                .iter()
                .all(|value| value.is_finite() && value.abs() <= 1_000_000.)
    }
    fn outline_band_geometry(edges: &[[f32; 4]]) -> (f32, f32) {
        let min_y = edges
            .iter()
            .map(|e| e[1].min(e[3]))
            .fold(f32::INFINITY, f32::min);
        let max_y = edges
            .iter()
            .map(|e| e[1].max(e[3]))
            .fold(f32::NEG_INFINITY, f32::max);
        (
            min_y,
            ((max_y - min_y) / OUTLINE_BANDS as f32).max(0.000001),
        )
    }
    fn edge_in_outline_band(edge: &[f32; 4], min_y: f32, band_height: f32, band: usize) -> bool {
        let low = min_y + (band as f32 - 1.) * band_height;
        let high = min_y + (band as f32 + 2.) * band_height;
        edge[1].min(edge[3]) <= high && edge[1].max(edge[3]) >= low
    }
    // Exact preflight for the cache owner. Shares admission and band membership
    // with upload, and allocates neither CPU vectors nor GPU resources.
    fn outline_bytes(segments: &[f32]) -> Option<usize> {
        if !Self::valid_outline_segments(segments) {
            return None;
        }
        let edges = segments.as_chunks::<4>().0;
        let (min_y, band_height) = Self::outline_band_geometry(edges);
        let references: usize = (0..OUTLINE_BANDS)
            .map(|band| {
                edges
                    .iter()
                    .filter(|edge| Self::edge_in_outline_band(edge, min_y, band_height, band))
                    .count()
            })
            .sum();
        Some((1 + OUTLINE_BANDS + edges.len() + references.div_ceil(4)) * 16)
    }
    // Each band includes edges in its own y interval and one neighboring band
    // on either side. That includes every possible crossing and every edge
    // within a pixel when pixel height <= band height. Downscaled outlines use
    // the bounded full scan instead. Packed indices avoid duplicating geometry.
    fn pack_outline(segments: &[f32]) -> Vec<[f32; 4]> {
        let edges = segments.as_chunks::<4>().0;
        let edge_count = edges.len();
        let (min_y, band_height) = Self::outline_band_geometry(edges);
        let index_base = 1 + OUTLINE_BANDS + edge_count;
        let mut packed = vec![[0.; 4]; 1 + OUTLINE_BANDS];
        packed[0] = [min_y, band_height, edge_count as f32, index_base as f32];
        packed.extend_from_slice(edges);
        let mut indices = Vec::new();
        for band in 0..OUTLINE_BANDS {
            let start = indices.len();
            for (index, edge) in edges.iter().enumerate() {
                if Self::edge_in_outline_band(edge, min_y, band_height, band) {
                    indices.push(index as f32);
                }
            }
            packed[1 + band] = [start as f32, (indices.len() - start) as f32, 0., 0.];
        }
        indices.resize(indices.len().div_ceil(4) * 4, 0.);
        packed.extend_from_slice(indices.as_chunks::<4>().0);
        packed
    }
    fn outline(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        segments: Vec<f32>,
        packed: Vec<[f32; 4]>,
    ) -> Outline {
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Mantle variable glyph outline"),
            contents: bytemuck::cast_slice(&packed),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Mantle outline bindings"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        Outline {
            _buffer: buffer,
            bind,
            segments,
            gpu_bytes: packed.len() * 16,
        }
    }
    fn upload_outline(&mut self, id: u64, segments: &[f32]) -> Result<(), String> {
        if id == 0 || self.resources.contains_key(&id) || !Self::valid_outline_segments(segments) {
            return Err("Invalid outline id, segment count, or coordinates".into());
        }
        let needed = std::mem::size_of_val(segments);
        let packed = Self::pack_outline(segments);
        let packed_bytes = packed.len() * 16;
        let retained = self.outline_buffer_bytes
            - self
                .outlines
                .get(&id)
                .map_or(0, |outline| outline.gpu_bytes);
        if retained + packed_bytes > MAX_OUTLINE_BYTES
            || self.outline_upload_bytes + needed > MAX_OUTLINE_BYTES
            || (!self.outlines.contains_key(&id) && self.outlines.len() >= MAX_OUTLINES)
        {
            return Err("GPU outline resource/upload budget exhausted".into());
        }
        let outline = Self::outline(
            &self.device,
            &self.outline_layout,
            segments.to_vec(),
            packed,
        );
        self.check_fault()?;
        self.retain_outline(id, outline);
        self.frame_pending = true;
        self.outline_upload_bytes += needed;
        Ok(())
    }
    // Random variable weights upload many distinct outlines each frame. Keep
    // exact owned-byte accounting instead of scanning the entire retained cache
    // for each upload. Mutation follows successful validation/GPU construction.
    fn retain_outline(&mut self, id: u64, outline: Outline) {
        let bytes = outline.gpu_bytes;
        if let Some(previous) = self.outlines.insert(id, outline) {
            self.outline_buffer_bytes -= previous.gpu_bytes;
        }
        self.outline_buffer_bytes += bytes;
    }
    fn remove_outline(&mut self, id: u64) {
        if let Some(outline) = self.outlines.remove(&id) {
            self.outline_buffer_bytes -= outline.gpu_bytes;
        }
    }
    fn check_fault(&self) -> Result<(), String> {
        if let Some(error) = self.faults.lock().unwrap_or_else(|e| e.into_inner()).take() {
            return Err(error);
        }
        Ok(())
    }
    fn recover(&mut self) -> Result<(), String> {
        if let Some(error) = &self.fatal {
            return Err(error.clone());
        }
        let _ = self.device.poll(wgpu::PollType::Poll);
        let loss = self.lost.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(loss) = loss {
            if self.reconstructs != 0 {
                let error = format!("{loss}; device reconstruction already attempted");
                self.fatal = Some(error.clone());
                return Err(error);
            }
            // A failed rebuild remains fatal on later invalidations. A successful
            // replacement below resets this state together with the device.
            self.fatal = Some(format!("{loss}; device reconstruction failed"));
            self.reconstructs = 1;
            // Release the old surface before creating a replacement for its layer.
            self.surface = None;
            let mut replacement = Self::new(self.source)
                .map_err(|e| format!("{loss}; reconstruction failed: {e}"))?;
            replacement.reconstructs = 1;
            replacement.submissions = self.submissions;
            replacement.draw_calls = self.draw_calls;
            replacement.unchanged_skips = self.unchanged_skips;
            for (id, resource) in &self.resources {
                replacement.upload(
                    *id,
                    resource.width,
                    resource.height,
                    resource.kind,
                    &resource.bytes,
                )?;
            }
            for (id, outline) in &self.outlines {
                replacement.upload_outline(*id, &outline.segments)?;
            }
            replacement.outline_upload_bytes = self.outline_upload_bytes;
            replacement.commands = self.commands.clone();
            replacement.viewport = self.viewport;
            replacement.scale = self.scale;
            replacement.pixels = self.pixels;
            replacement.prepare();
            *self = replacement;
        }
        self.check_fault()
    }
    fn upload(
        &mut self,
        id: u64,
        width: u32,
        height: u32,
        kind: u32,
        bytes: &[u8],
    ) -> Result<(), String> {
        if id == 0
            || self.outlines.contains_key(&id)
            || width == 0
            || height == 0
            || width > MAX_SIDE
            || height > MAX_SIDE
            || !(1..=2).contains(&kind)
        {
            return Err("Invalid texture id, dimensions, or kind".into());
        }
        let needed = width as usize * height as usize * if kind == 1 { 1 } else { 4 };
        if bytes.len() != needed {
            return Err("Texture byte length does not match dimensions".into());
        }
        let retained: usize = self
            .resources
            .iter()
            .filter(|(key, _)| **key != id)
            .map(|(_, r)| r.bytes.len())
            .sum();
        let coverage: usize = self
            .resources
            .iter()
            .filter(|(key, r)| **key != id && r.kind == 1)
            .map(|(_, r)| r.bytes.len())
            .sum();
        if retained + needed > MAX_TEXTURE_BYTES
            || (kind == 1 && coverage + needed > MAX_COVERAGE_BYTES)
            || (!self.resources.contains_key(&id) && self.resources.len() >= MAX_TEXTURES)
        {
            return Err("GPU texture resource budget exhausted".into());
        }
        let resource = Self::resource(
            &self.device,
            &self.queue,
            &self.texture_layout,
            &self.sampler,
            width,
            height,
            kind,
            bytes.to_vec(),
        );
        self.check_fault()?;
        self.resources.insert(id, resource);
        self.frame_pending = true;
        Ok(())
    }
    fn validate(&self, commands: &[MantleGpuCommand]) -> Result<(), String> {
        if commands.len() > MAX_COMMANDS {
            return Err("GPU command budget exhausted".into());
        }
        for c in commands {
            let values = c
                .rect
                .array()
                .into_iter()
                .chain(c.clip.array())
                .chain(c.color.array())
                .chain(c.border_color.array())
                .chain([c.border_width, c.radius, c.u0, c.v0, c.u1, c.v1]);
            if values
                .into_iter()
                .any(|v| !v.is_finite() || v.abs() > 1_000_000.)
                || c.rect.width < 0.
                || c.rect.height < 0.
                || c.clip.width < 0.
                || c.clip.height < 0.
                || c.border_width < 0.
                || c.radius < 0.
                || c.kind > 3
                || c.color
                    .array()
                    .into_iter()
                    .chain(c.border_color.array())
                    .any(|v| !(0. ..=1.).contains(&v))
            {
                return Err("Invalid GPU command geometry/color".into());
            }
            if (1..=2).contains(&c.kind)
                && self
                    .resources
                    .get(&c.texture)
                    .is_none_or(|r| r.kind != c.kind)
            {
                return Err(format!("Missing or incompatible GPU texture {}", c.texture));
            }
            if (1..=2).contains(&c.kind)
                && [c.u0, c.v0, c.u1, c.v1]
                    .iter()
                    .any(|v| !(0. ..=1.).contains(v))
            {
                return Err("Texture UV coordinates must be in [0,1]".into());
            }
            if c.kind == 3
                && (!self.outlines.contains_key(&c.texture) || c.u1 <= c.u0 || c.v1 <= c.v0)
            {
                return Err(format!(
                    "Missing outline or invalid outline coordinates {}",
                    c.texture
                ));
            }
        }
        Ok(())
    }
    fn validate_outline_work(
        &self,
        commands: &[MantleGpuCommand],
        viewport: [f32; 4],
        scale: f32,
    ) -> Result<(), String> {
        let mut work = 0.;
        for c in commands.iter().filter(|c| c.kind == 3) {
            let left = c.rect.x.max(c.clip.x).max(viewport[2]);
            let top = c.rect.y.max(c.clip.y).max(viewport[3]);
            let right = (c.rect.x + c.rect.width)
                .min(c.clip.x + c.clip.width)
                .min(viewport[2] + viewport[0]);
            let bottom = (c.rect.y + c.rect.height)
                .min(c.clip.y + c.clip.height)
                .min(viewport[3] + viewport[1]);
            if right > left && bottom > top {
                let pixels = (f64::from((right - left) * scale).ceil() + 2.)
                    * (f64::from((bottom - top) * scale).ceil() + 2.);
                work += pixels * (self.outlines[&c.texture].segments.len() / 4) as f64;
            }
        }
        if work > MAX_OUTLINE_PIXEL_EDGES {
            return Err("GPU visible outline work budget exhausted".into());
        }
        Ok(())
    }
    fn prepare(&mut self) {
        let required = (self.commands.len().max(1) as u64 * COMMAND_BYTES)
            .next_power_of_two()
            .max(COMMAND_BYTES);
        if required > self.storage_size {
            self.storage_size = required;
            self.storage = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Mantle command buffer"),
                size: required,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.data_bind = Self::data_bind(
                &self.device,
                &self.data_layout,
                &self.uniform,
                &self.storage,
            );
        }
        let mut values = Vec::with_capacity(self.commands.len() * 6);
        for c in &self.commands {
            values.extend([
                c.rect.array(),
                c.clip.array(),
                c.color.array(),
                c.border_color.array(),
                [c.u0, c.v0, c.u1, c.v1],
                [c.radius, c.border_width, c.kind as f32, self.scale],
            ]);
        }
        self.queue
            .write_buffer(&self.uniform, 0, bytemuck::cast_slice(&self.viewport));
        if !values.is_empty() {
            self.queue
                .write_buffer(&self.storage, 0, bytemuck::cast_slice(&values));
        }
    }
    fn configure(&mut self) {
        if let Some(surface) = &self.surface {
            surface.configure(
                &self.device,
                &wgpu::SurfaceConfiguration {
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    format: self.surface_format,
                    width: self.pixels.0,
                    height: self.pixels.1,
                    present_mode: wgpu::PresentMode::Fifo,
                    desired_maximum_frame_latency: SURFACE_FRAME_LATENCY,
                    alpha_mode: self.surface_alpha_mode,
                    view_formats: vec![],
                },
            );
        }
        self.configured = self.pixels;
    }
    fn target(&self) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Mantle viewport readback target"),
            size: wgpu::Extent3d {
                width: self.pixels.0,
                height: self.pixels.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }
    fn draw(&mut self, view: &wgpu::TextureView, capture: bool) -> wgpu::CommandEncoder {
        // Surface painting must not compile an unused readback pipeline. Headless
        // renderers already use RGBA, so readback reuses their normal pipeline.
        if capture
            && self.surface_format != wgpu::TextureFormat::Rgba8UnormSrgb
            && self.capture_pipeline.is_none()
        {
            let shader = self
                .device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Mantle readback quad shader"),
                    source: wgpu::ShaderSource::Wgsl(include_str!("quad.wgsl").into()),
                });
            let layout = self
                .device
                .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("Mantle readback pipeline layout"),
                    bind_group_layouts: &[
                        Some(&self.data_layout),
                        Some(&self.texture_layout),
                        Some(&self.outline_layout),
                    ],
                    immediate_size: 0,
                });
            self.capture_pipeline = Some(Self::pipeline(
                &self.device,
                &layout,
                &shader,
                wgpu::TextureFormat::Rgba8UnormSrgb,
            ));
        }
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Mantle page frame"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Mantle ordered page paint"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(if capture {
                self.capture_pipeline.as_ref().unwrap_or(&self.pipeline)
            } else {
                &self.pipeline
            });
            pass.set_bind_group(0, &self.data_bind, &[]);
            let mut index = 0;
            while index < self.commands.len() {
                let kind = self.commands[index].kind;
                let id = if kind == 0 {
                    0
                } else {
                    self.commands[index].texture
                };
                let mut end = index + 1;
                while end < self.commands.len()
                    && self.commands[end].kind == kind
                    && (if kind == 0 {
                        0
                    } else {
                        self.commands[end].texture
                    }) == id
                {
                    end += 1;
                }
                let resource = if kind == 1 || kind == 2 {
                    &self.resources[&id]
                } else {
                    &self.dummy
                };
                let outline = if kind == 3 {
                    &self.outlines[&id]
                } else {
                    &self.dummy_outline
                };
                pass.set_bind_group(1, &resource.bind, &[]);
                pass.set_bind_group(2, &outline.bind, &[]);
                pass.draw(0..6, index as u32..end as u32);
                self.draw_calls += 1;
                index = end;
            }
        }
        encoder
    }
    fn render(
        &mut self,
        commands: &[MantleGpuCommand],
        width: f32,
        height: f32,
        scale: f32,
        scroll_x: f32,
        scroll_y: f32,
    ) -> Result<i32, String> {
        self.render_with_policy(commands, [width, height, scroll_x, scroll_y], scale, false)
    }
    fn render_with_policy(
        &mut self,
        commands: &[MantleGpuCommand],
        viewport: [f32; 4],
        scale: f32,
        skip_unchanged: bool,
    ) -> Result<i32, String> {
        self.recover()?;
        let [width, height, scroll_x, scroll_y] = viewport;
        if [width, height, scale, scroll_x, scroll_y]
            .iter()
            .any(|v| !v.is_finite())
            || width < 0.
            || height < 0.
            || !(0.5..=4.).contains(&scale)
            || scroll_x.abs() > 1_000_000.
            || scroll_y.abs() > 1_000_000.
        {
            return Err("Invalid viewport dimensions or scale".into());
        }
        if width == 0. || height == 0. {
            self.pixels = (0, 0);
            self.headless = None;
            return Ok(1);
        }
        let pixels = (
            (width * scale).ceil() as u32,
            (height * scale).ceil() as u32,
        );
        if pixels.0 > MAX_SIDE
            || pixels.1 > MAX_SIDE
            || u64::from(pixels.0) * u64::from(pixels.1) > MAX_FRAME_PIXELS
        {
            return Err("GPU viewport pixel budget exhausted".into());
        }
        if skip_unchanged
            && !self.frame_pending
            && self.pixels == pixels
            && self.viewport == viewport
            && self.scale == scale
            && self.commands == commands
        {
            self.unchanged_skips += 1;
            return Ok(1);
        }
        self.validate(commands)?;
        self.validate_outline_work(commands, [width, height, scroll_x, scroll_y], scale)?;
        self.outline_upload_bytes = 0;
        self.frame_pending = true;
        self.commands = commands.to_vec();
        self.viewport = [width, height, scroll_x, scroll_y];
        self.scale = scale;
        self.pixels = pixels;
        self.prepare();
        if self.surface.is_none() && self.source.is_headless() {
            if self.configured != pixels || self.headless.is_none() {
                self.headless = Some(self.target());
                self.configured = pixels;
            }
            let view = self
                .headless
                .as_ref()
                .unwrap()
                .create_view(&Default::default());
            let encoder = self.draw(&view, true);
            self.queue.submit([encoder.finish()]);
            self.submissions += 1;
            self.check_fault()?;
            self.frame_pending = false;
            return Ok(0);
        }
        if self.configured != pixels {
            self.configure();
        }
        for attempt in 0..2 {
            let current = self
                .surface
                .as_ref()
                .ok_or("GPU surface unavailable")?
                .get_current_texture();
            let reconfigure = matches!(&current, wgpu::CurrentSurfaceTexture::Suboptimal(_));
            match current {
                wgpu::CurrentSurfaceTexture::Success(frame)
                | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                    let view = frame.texture.create_view(&Default::default());
                    let encoder = self.draw(&view, false);
                    self.queue.submit([encoder.finish()]);
                    self.submissions += 1;
                    frame.present();
                    if reconfigure {
                        self.configured = (0, 0);
                    }
                    self.check_fault()?;
                    self.frame_pending = false;
                    return Ok(0);
                }
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                    return Ok(1);
                }
                wgpu::CurrentSurfaceTexture::Outdated if attempt == 0 => self.configure(),
                wgpu::CurrentSurfaceTexture::Lost if attempt == 0 => {
                    self.surface = None;
                    self.surface = create_surface(&self.instance, self.source)?;
                    self.configure();
                }
                failure => return Err(format!("GPU surface acquisition: {failure:?}")),
            }
        }
        Err("GPU surface recovery exhausted".into())
    }
    fn capture(&mut self) -> Result<Vec<u8>, String> {
        self.recover()?;
        if self.pixels.0 == 0 || self.pixels.1 == 0 {
            return Err("No nonzero GPU frame to capture".into());
        }
        // Removed textures invalidate capture until the caller submits a fresh scene.
        self.validate(&self.commands)?;
        self.validate_outline_work(&self.commands, self.viewport, self.scale)?;
        let target = self.target();
        let view = target.create_view(&Default::default());
        let mut encoder = self.draw(&view, true);
        let row = (self.pixels.0 * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let size = u64::from(row) * u64::from(self.pixels.1);
        self.capture_peak_bytes = self
            .capture_peak_bytes
            .max(size + u64::from(self.pixels.0) * u64::from(self.pixels.1) * 4);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Mantle GPU readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(self.pixels.1),
                },
            },
            wgpu::Extent3d {
                width: self.pixels.0,
                height: self.pixels.1,
                depth_or_array_layers: 1,
            },
        );
        let submission = self.queue.submit([encoder.finish()]);
        self.submissions += 1;
        let (sender, receiver) = std::sync::mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(10)),
            })
            .map_err(|e| format!("GPU readback poll: {e}"))?;
        receiver
            .recv_timeout(Duration::from_secs(1))
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let mapped = buffer.slice(..).get_mapped_range();
        let mut bytes = Vec::with_capacity(self.pixels.0 as usize * self.pixels.1 as usize * 4);
        for line in mapped.chunks_exact(row as usize) {
            bytes.extend_from_slice(&line[..self.pixels.0 as usize * 4]);
        }
        drop(mapped);
        buffer.unmap();
        self.check_fault()?;
        Ok(bytes)
    }
    fn stats(&self) -> String {
        let textures: usize = self.resources.values().map(|r| r.bytes.len()).sum();
        let outline_sources: usize = self.outlines.values().map(|r| r.segments.len() * 4).sum();
        let outlines = self.outline_buffer_bytes;
        let target = if self.headless.is_some() {
            u64::from(self.pixels.0) * u64::from(self.pixels.1) * 4
        } else {
            0
        };
        serde_json::json!({"backend":BACKEND,"adapter":self.adapter.get_info().name,"adapter_inter_stage_variables":self.adapter.limits().max_inter_stage_shader_variables,"requested_inter_stage_variables":self.device.limits().max_inter_stage_shader_variables,"submissions":self.submissions,"unchanged_skips":self.unchanged_skips,"draw_calls":self.draw_calls,"texture_bytes":textures as u64+1+target,"buffer_bytes":self.storage_size+16+self.dummy_outline.gpu_bytes as u64+outlines as u64,"source_bytes":textures+1+outline_sources,"outline_buffer_bytes":outlines,"outline_source_bytes":outline_sources,"outline_index_bytes":outlines-outline_sources,"outline_count":self.outlines.len(),"outline_upload_bytes_since_frame":self.outline_upload_bytes,"command_bytes":self.commands.len()*std::mem::size_of::<MantleGpuCommand>(),"texture_count":self.resources.len(),"reconstruction_count":self.reconstructs,"width":self.pixels.0,"height":self.pixels.1,"capture_peak_transient_bytes":self.capture_peak_bytes,"swapchain_bytes_included":false,"requested_surface_frame_latency":SURFACE_FRAME_LATENCY}).to_string()
    }
}

thread_local! {static LAST_ERROR:RefCell<String>=const {RefCell::new(String::new())};}
fn c_string(text: String) -> *mut c_char {
    CString::new(text.replace('\0', "�")).unwrap().into_raw()
}
fn call(handle: *mut c_void, action: impl FnOnce(&mut Renderer) -> Result<i32, String>) -> i32 {
    if handle.is_null() {
        LAST_ERROR.with(|e| *e.borrow_mut() = "Null renderer handle".into());
        return -1;
    }
    // SAFETY: caller supplies a live, exclusively accessed Renderer handle.
    let renderer = unsafe { &mut *handle.cast::<Renderer>() };
    match catch_unwind(AssertUnwindSafe(|| action(renderer))) {
        Ok(Ok(result)) => {
            renderer.error.clear();
            result
        }
        Ok(Err(error)) => {
            renderer.error = error;
            -1
        }
        Err(_) => {
            renderer.error = "GPU operation panicked; renderer is unavailable".into();
            renderer.fatal = Some(renderer.error.clone());
            -1
        }
    }
}
/// # Safety
/// A nonnull layer is a CAMetalLayer retained by the caller until destruction.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_renderer_create(layer: *mut c_void) -> *mut c_void {
    create_renderer(SurfaceSource::from_layer(layer))
}
/// Create a renderer presenting to a Linux Wayland or X11 window.
/// # Safety
/// The display and window behind both raw handles must stay alive until
/// mantle_renderer_destroy, and every call must stay on one owner thread.
#[cfg(target_os = "linux")]
pub unsafe fn mantle_renderer_create_window(
    display: raw_window_handle::RawDisplayHandle,
    window: raw_window_handle::RawWindowHandle,
) -> *mut c_void {
    create_renderer(SurfaceSource::Window(display, window))
}
fn create_renderer(source: SurfaceSource) -> *mut c_void {
    match catch_unwind(AssertUnwindSafe(|| Renderer::new(source))) {
        Ok(Ok(renderer)) => Box::into_raw(Box::new(renderer)).cast(),
        result => {
            LAST_ERROR.with(|e| {
                *e.borrow_mut() = match result {
                    Ok(Err(error)) => error,
                    _ => "GPU initialization panicked".into(),
                }
            });
            std::ptr::null_mut()
        }
    }
}
/// # Safety
/// Handle is null or a live renderer not subsequently reused.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_renderer_destroy(handle: *mut c_void) {
    if !handle.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            drop(unsafe { Box::from_raw(handle.cast::<Renderer>()) })
        }));
    }
}
/// # Safety
/// Handle is live and serialized. data is readable for length bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_renderer_upload(
    handle: *mut c_void,
    id: u64,
    width: u32,
    height: u32,
    kind: u32,
    data: *const u8,
    length: usize,
) -> i32 {
    call(handle, |r| {
        if data.is_null() || length > MAX_TEXTURE_BYTES {
            return Err("Invalid texture buffer".into());
        }
        r.recover()?;
        r.upload(id, width, height, kind, unsafe {
            std::slice::from_raw_parts(data, length)
        })?;
        Ok(0)
    })
}
/// # Safety
/// segments contains float_count initialized f32s, except a null pointer is
/// allowed and returns zero. This query retains no memory and needs no handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_renderer_outline_bytes(
    segments: *const f32,
    float_count: usize,
) -> usize {
    if segments.is_null() || float_count > MAX_OUTLINE_SEGMENTS * 4 {
        return 0;
    }
    let segments = unsafe { std::slice::from_raw_parts(segments, float_count) };
    Renderer::outline_bytes(segments).unwrap_or(0)
}
/// # Safety
/// Handle is live and serialized. segments contains float_count initialized f32s.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_renderer_upload_outline(
    handle: *mut c_void,
    id: u64,
    segments: *const f32,
    float_count: usize,
) -> i32 {
    call(handle, |r| {
        if segments.is_null() || float_count > MAX_OUTLINE_SEGMENTS * 4 {
            return Err("Invalid outline buffer".into());
        }
        r.recover()?;
        r.upload_outline(id, unsafe {
            std::slice::from_raw_parts(segments, float_count)
        })?;
        Ok(0)
    })
}
/// # Safety
/// Handle is live and serialized. Removed resources must not be used in a frame.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_renderer_remove(handle: *mut c_void, id: u64) {
    call(handle, |r| {
        r.resources.remove(&id);
        r.remove_outline(id);
        r.frame_pending = true;
        Ok(0)
    });
}
/// # Safety
/// Handle is live and serialized; commands points to count initialized commands.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_renderer_render(
    handle: *mut c_void,
    commands: *const MantleGpuCommand,
    count: usize,
    width: f32,
    height: f32,
    scale: f32,
    scroll_x: f32,
    scroll_y: f32,
) -> i32 {
    call(handle, |r| {
        if count > MAX_COMMANDS || (commands.is_null() && count != 0) {
            return Err("Invalid GPU command buffer".into());
        }
        let commands = if count == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(commands, count) }
        };
        r.render(commands, width, height, scale, scroll_x, scroll_y)
    })
}
/// # Safety
/// Same requirements as mantle_renderer_render. Only use for animation ticks;
/// exposure and other native surface invalidations need unconditional rendering.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_renderer_render_if_changed(
    handle: *mut c_void,
    commands: *const MantleGpuCommand,
    count: usize,
    width: f32,
    height: f32,
    scale: f32,
    scroll_x: f32,
    scroll_y: f32,
) -> i32 {
    call(handle, |r| {
        if count > MAX_COMMANDS || (commands.is_null() && count != 0) {
            return Err("Invalid GPU command buffer".into());
        }
        let commands = if count == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(commands, count) }
        };
        r.render_with_policy(commands, [width, height, scroll_x, scroll_y], scale, true)
    })
}
/// # Safety
/// Handle is live and serialized. Output pointers are nonnull and writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_renderer_capture(
    handle: *mut c_void,
    data: *mut *mut u8,
    width: *mut u32,
    height: *mut u32,
) -> usize {
    if data.is_null() || width.is_null() || height.is_null() {
        return 0;
    }
    unsafe {
        *data = std::ptr::null_mut();
        *width = 0;
        *height = 0;
    }
    let mut length = 0;
    call(handle, |r| {
        let bytes = r.capture()?.into_boxed_slice();
        length = bytes.len();
        unsafe {
            *width = r.pixels.0;
            *height = r.pixels.1;
            *data = Box::into_raw(bytes).cast::<u8>();
        }
        Ok(0)
    });
    length
}
/// # Safety
/// data/length is exactly a previously returned capture allocation, freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_renderer_bytes_free(data: *mut u8, length: usize) {
    if !data.is_null() {
        unsafe {
            drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
                data, length,
            )));
        }
    }
}
/// # Safety
/// Handle is null or live and serialized. Free the result with string_free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_renderer_stats(handle: *mut c_void) -> *mut c_char {
    if handle.is_null() {
        return c_string("{}".into());
    }
    c_string(unsafe { &*handle.cast::<Renderer>() }.stats())
}
/// # Safety
/// Handle is null or live and serialized. Free the result with string_free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_renderer_error(handle: *mut c_void) -> *mut c_char {
    c_string(if handle.is_null() {
        LAST_ERROR.with(|e| e.borrow().clone())
    } else {
        unsafe { &*handle.cast::<Renderer>() }.error.clone()
    })
}
/// # Safety
/// text is null or a renderer string allocation that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_renderer_string_free(text: *mut c_char) {
    if !text.is_null() {
        unsafe {
            drop(CString::from_raw(text));
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn renderer_accepts_ios_varying_limit_without_weakening_resource_requirements() {
        let mut available = wgpu::Limits {
            max_inter_stage_shader_variables: 15,
            ..wgpu::Limits::default()
        };
        assert!(super::renderer_limits(&available).is_ok());
        available.max_inter_stage_shader_variables = 2;
        assert!(
            super::renderer_limits(&available)
                .unwrap_err()
                .contains("max_inter_stage_shader_variables")
        );
        available.max_inter_stage_shader_variables = 15;
        available.max_texture_dimension_2d = 4096;
        assert!(
            super::renderer_limits(&available)
                .unwrap_err()
                .contains("max_texture_dimension_2d")
        );
    }

    use super::*;
    fn gpu() -> Renderer {
        Renderer::new(SurfaceSource::Headless).expect("macOS tests require a real Metal GPU")
    }
    fn color(r: f32, g: f32, b: f32, a: f32) -> MantleGpuColor {
        MantleGpuColor { r, g, b, a }
    }
    fn rect(x: f32, y: f32, width: f32, height: f32) -> MantleGpuRect {
        MantleGpuRect {
            x,
            y,
            width,
            height,
        }
    }
    fn quad(rectangle: MantleGpuRect, color: MantleGpuColor) -> MantleGpuCommand {
        MantleGpuCommand {
            rect: rectangle,
            clip: rect(-1000., -1000., 2000., 2000.),
            color,
            border_color: color,
            u1: 1.,
            v1: 1.,
            ..Default::default()
        }
    }
    fn pixel(bytes: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
        bytes[(y * width + x) * 4..(y * width + x + 1) * 4]
            .try_into()
            .unwrap()
    }
    fn close(actual: [u8; 4], expected: [u8; 4]) {
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(a, b)| a.abs_diff(b) <= 3),
            "{actual:?} != {expected:?}"
        );
    }
    #[test]
    fn metal_order_clip_rounding_and_border_readback() {
        let mut r = gpu();
        let red = quad(rect(0., 0., 64., 64.), color(1., 0., 0., 1.));
        let mut blue = quad(rect(8., 8., 48., 48.), color(0., 0., 1., 1.));
        blue.radius = 12.;
        blue.border_width = 4.;
        blue.border_color = color(0., 1., 0., 1.);
        let mut clip = quad(rect(0., 0., 64., 64.), color(1., 1., 0., 1.));
        clip.clip = rect(30., 30., 4., 4.);
        r.render(&[red, blue, clip], 64., 64., 1., 0., 0.).unwrap();
        let bytes = r.capture().unwrap();
        close(pixel(&bytes, 64, 2, 2), [255, 0, 0, 255]);
        close(pixel(&bytes, 64, 8, 8), [255, 0, 0, 255]);
        close(pixel(&bytes, 64, 32, 9), [0, 255, 0, 255]);
        close(pixel(&bytes, 64, 20, 20), [0, 0, 255, 255]);
        close(pixel(&bytes, 64, 31, 31), [255, 255, 0, 255]);
        close(pixel(&bytes, 64, 35, 31), [0, 0, 255, 255]);
        assert_eq!(r.draw_calls, 2); // One adjacent solid batch per render/capture.
        assert!(r.capture_pipeline.is_none()); // Headless capture reuses its pipeline.
    }
    #[test]
    fn metal_alpha_composites_in_linear_light() {
        let mut r = gpu();
        let blue = quad(rect(0., 0., 16., 16.), color(0., 0., 1., 1.));
        let red = quad(rect(0., 0., 16., 16.), color(1., 0., 0., 0.5));
        r.render(&[blue, red], 16., 16., 1., 0., 0.).unwrap();
        close(pixel(&r.capture().unwrap(), 16, 8, 8), [188, 0, 188, 255]);
    }
    #[test]
    fn metal_coverage_rgba_and_adjacent_texture_order() {
        let mut r = gpu();
        r.upload(1, 1, 1, 1, &[128]).unwrap();
        r.upload(2, 1, 1, 2, &[0, 255, 0, 128]).unwrap();
        let mut glyph = quad(rect(0., 0., 16., 16.), color(0., 0., 0., 1.));
        glyph.texture = 1;
        glyph.kind = 1;
        let mut image = quad(rect(16., 0., 16., 16.), color(1., 1., 1., 1.));
        image.texture = 2;
        image.kind = 2;
        image.color.a = 0.5; // Color emoji must also honor CSS text opacity.
        let top = quad(rect(15., 7., 3., 3.), color(1., 0., 0., 1.));
        r.render(&[glyph, image, top], 32., 16., 1., 0., 0.)
            .unwrap();
        let bytes = r.capture().unwrap();
        close(pixel(&bytes, 32, 8, 8), [187, 187, 187, 255]);
        close(pixel(&bytes, 32, 24, 8), [225, 255, 225, 255]);
        close(pixel(&bytes, 32, 16, 8), [255, 0, 0, 255]);
        assert_eq!(r.draw_calls, 6);
    }
    #[test]
    fn metal_scaled_transparency_has_no_dark_color_fringe() {
        let mut r = gpu();
        r.upload(1, 2, 1, 2, &[255, 0, 0, 255, 0, 0, 0, 0]).unwrap();
        let mut image = quad(rect(0., 0., 16., 8.), color(1., 1., 1., 1.));
        image.texture = 1;
        image.kind = 2;
        r.render(&[image], 16., 8., 1., 0., 0.).unwrap();
        let bytes = r.capture().unwrap();
        // Red over white keeps red at full intensity throughout the alpha edge.
        // Interpolating straight RGB before premultiplication makes it too dark.
        for x in 0..16 {
            let actual = pixel(&bytes, 16, x, 4);
            assert_eq!(actual[0], 255, "dark fringe at {x}: {actual:?}");
            assert_eq!(actual[1], actual[2]);
        }
        close(pixel(&bytes, 16, 7, 4), [255, 177, 177, 255]);
    }
    #[test]
    fn metal_scroll_scale_and_viewport_only_capture() {
        let mut r = gpu();
        let red = quad(rect(8., 108., 8., 8.), color(1., 0., 0., 1.));
        r.render(&[red], 32., 32., 2., 0., 100.).unwrap();
        let bytes = r.capture().unwrap();
        assert_eq!(bytes.len(), 64 * 64 * 4);
        close(pixel(&bytes, 64, 20, 20), [255, 0, 0, 255]);
        close(pixel(&bytes, 64, 10, 10), [255, 255, 255, 255]);
        let submissions = r.submissions;
        assert_eq!(r.render(&[], 0., 0., 2., 0., 0.).unwrap(), 1);
        assert_eq!(r.submissions, submissions);
        assert!(r.capture().is_err());
    }
    #[test]
    fn metal_rejects_invalid_resources_and_commands_atomically() {
        let mut r = gpu();
        r.upload(1, 1, 1, 1, &[255]).unwrap();
        assert!(r.upload(1, 2, 2, 1, &[1]).is_err());
        assert_eq!(r.resources[&1].bytes, [255]);
        assert!(r.upload(2, 8192, 8192, 1, &[0]).is_err());
        assert!(r.upload(0, 1, 1, 1, &[255]).is_err());
        let mut command = quad(rect(0., 0., 10., 10.), color(1., 0., 0., 1.));
        command.kind = 1;
        command.texture = 99;
        assert!(r.render(&[command], 32., 32., 1., 0., 0.).is_err());
        command.kind = 0;
        command.rect.x = f32::NAN;
        assert!(r.render(&[command], 32., 32., 1., 0., 0.).is_err());
        assert!(r.render(&[], 8192., 8192., 1., 0., 0.).is_err());
        assert_eq!(r.submissions, 0);
    }
    #[test]
    fn metal_rebuilds_device_once_and_reuploads_sources() {
        let mut r = gpu();
        r.upload(7, 1, 1, 2, &[0, 0, 255, 255]).unwrap();
        let mut image = quad(rect(0., 0., 8., 8.), color(1., 1., 1., 1.));
        image.texture = 7;
        image.kind = 2;
        r.render(&[image], 8., 8., 1., 0., 0.).unwrap();
        *r.lost.lock().unwrap() = Some("injected device-loss notification".into());
        r.recover().unwrap();
        assert_eq!(r.reconstructs, 1);
        close(pixel(&r.capture().unwrap(), 8, 4, 4), [0, 0, 255, 255]);
        *r.lost.lock().unwrap() = Some("second loss".into());
        assert!(r.recover().unwrap_err().contains("already attempted"));
        assert!(r.recover().unwrap_err().contains("already attempted"));
    }
    fn polygon(points: &[(f32, f32)]) -> Vec<f32> {
        points
            .iter()
            .zip(points.iter().cycle().skip(1))
            .take(points.len())
            .flat_map(|(a, b)| [a.0, a.1, b.0, b.1])
            .collect()
    }
    fn vector(id: u64, rectangle: MantleGpuRect, bounds: [f32; 4]) -> MantleGpuCommand {
        MantleGpuCommand {
            texture: id,
            kind: 3,
            u0: bounds[0],
            v0: bounds[1],
            u1: bounds[2],
            v1: bounds[3],
            ..quad(rectangle, color(0., 0., 0., 1.))
        }
    }
    #[test]
    fn metal_vector_nonzero_holes_overlaps_order_clip_scroll_and_scale() {
        let mut r = gpu();
        let mut edges = polygon(&[(2., 2.), (30., 2.), (30., 30.), (2., 30.)]);
        // Opposite winding cuts a hole; same winding overlap must not cut a seam.
        edges.extend(polygon(&[(10., 10.), (10., 22.), (22., 22.), (22., 10.)]));
        edges.extend(polygon(&[(3.5, 3.5), (8.5, 3.5), (8.5, 8.5), (3.5, 8.5)]));
        r.upload_outline(10, &edges).unwrap();
        r.upload(11, 1, 1, 2, &[255, 0, 0, 255]).unwrap();
        let mut background = quad(rect(0., 100., 32., 32.), color(1., 1., 1., 1.));
        background.texture = 11;
        background.kind = 2;
        let mut outline = vector(10, rect(0., 100., 32., 32.), [0., 0., 32., 32.]);
        outline.clip = rect(0., 100., 28., 32.);
        let foreground = quad(rect(4., 124., 4., 4.), color(0., 0., 1., 1.));
        for scale in [1, 2] {
            r.render(
                &[background, outline, foreground],
                32.,
                32.,
                scale as f32,
                0.,
                100.,
            )
            .unwrap();
            let bytes = r.capture().unwrap();
            let width = 32 * scale;
            close(pixel(&bytes, width, 5 * scale, 5 * scale), [0, 0, 0, 255]);
            close(
                pixel(&bytes, width, 16 * scale, 16 * scale),
                [255, 0, 0, 255],
            );
            close(
                pixel(&bytes, width, 29 * scale, 16 * scale),
                [255, 0, 0, 255],
            );
            close(
                pixel(&bytes, width, 5 * scale, 25 * scale),
                [0, 0, 255, 255],
            );
            // Pixel on an internal overlapping contour remains solid.
            close(pixel(&bytes, width, 3 * scale, 5 * scale), [0, 0, 0, 255]);
        }
        assert_eq!(r.draw_calls, 12);
    }
    #[test]
    fn metal_vector_subpixel_coverage_and_linear_alpha() {
        let mut r = gpu();
        r.upload_outline(1, &polygon(&[(4.25, 4.25), (27.75, 4.25), (4.25, 27.75)]))
            .unwrap();
        let mut outline = vector(1, rect(0., 0., 32., 32.), [0., 0., 32., 32.]);
        for scale in [1, 2] {
            r.render(&[outline], 32., 32., scale as f32, 0., 0.)
                .unwrap();
            let bytes = r.capture().unwrap();
            let width = 32 * scale;
            close(pixel(&bytes, width, 6 * scale, 6 * scale), [0, 0, 0, 255]);
            close(
                pixel(&bytes, width, 28 * scale, 28 * scale),
                [255, 255, 255, 255],
            );
            let edge = pixel(&bytes, width, 4 * scale, 10 * scale);
            assert!(
                edge[0] > 100 && edge[0] < 220,
                "subpixel coverage at {scale}x: {edge:?}"
            );
            assert_eq!(edge[0], edge[1]);
            assert_eq!(edge[1], edge[2]);
        }
        outline.color = color(1., 0., 0., 0.5);
        let blue = quad(rect(0., 0., 32., 32.), color(0., 0., 1., 1.));
        r.render(&[blue, outline], 32., 32., 1., 0., 0.).unwrap();
        close(pixel(&r.capture().unwrap(), 32, 6, 6), [188, 0, 188, 255]);
    }
    #[test]
    fn metal_vector_resources_are_bounded_atomic_and_reconstructed() {
        let mut r = gpu();
        let edges = polygon(&[(0., 0.), (8., 0.), (8., 8.), (0., 8.)]);
        r.upload_outline(1, &edges).unwrap();
        for bad in [&[0., 1., 2.][..], &[0., 0., f32::NAN, 1.][..], &[][..]] {
            assert!(r.upload_outline(1, bad).is_err());
        }
        assert!(
            r.upload_outline(1, &vec![0.; (MAX_OUTLINE_SEGMENTS + 1) * 4])
                .is_err()
        );
        assert!(r.upload(1, 1, 1, 1, &[255]).is_err());
        assert_eq!(r.outlines[&1].segments, edges);
        let wide = vector(1, rect(0., 0., 256., 256.), [0., 0., 8., 8.]);
        r.render(&[wide], 256., 256., 1., 0., 0.).unwrap();
        r.upload_outline(1, &vec![0.; MAX_OUTLINE_SEGMENTS * 4])
            .unwrap();
        assert!(r.capture().unwrap_err().contains("work budget"));
        r.upload_outline(1, &edges).unwrap();
        let command = vector(1, rect(0., 0., 8., 8.), [0., 0., 8., 8.]);
        r.render(&[command], 8., 8., 1., 0., 0.).unwrap();
        let stats: serde_json::Value = serde_json::from_str(&r.stats()).unwrap();
        assert_eq!(stats["outline_buffer_bytes"], r.outlines[&1].gpu_bytes);
        assert_eq!(stats["outline_source_bytes"], 64);
        assert_eq!(
            stats["buffer_bytes"],
            r.storage_size
                + 16
                + r.dummy_outline.gpu_bytes as u64
                + r.outlines[&1].gpu_bytes as u64
        );
        *r.lost.lock().unwrap() = Some("outline recovery test".into());
        r.recover().unwrap();
        close(pixel(&r.capture().unwrap(), 8, 4, 4), [0, 0, 0, 255]);
        r.remove_outline(1);
        assert_eq!(r.outline_buffer_bytes, 0);
        assert!(r.capture().is_err());
        // The upload budget counts replacements as well as retained resources.
        let maximal = vec![0.; MAX_OUTLINE_SEGMENTS * 4];
        for _ in 0..MAX_OUTLINE_BYTES / (MAX_OUTLINE_SEGMENTS * 16) {
            r.upload_outline(2, &maximal).unwrap();
        }
        assert!(
            r.upload_outline(2, &maximal)
                .unwrap_err()
                .contains("budget")
        );
        let expensive = vector(2, rect(0., 0., 1024., 1024.), [0., 0., 8., 8.]);
        assert!(
            r.render(&[expensive], 1024., 1024., 1., 0., 0.)
                .unwrap_err()
                .contains("work budget")
        );
        // Invisible work is culled by both viewport and clip before admission.
        let mut invisible = expensive;
        invisible.clip = rect(2048., 2048., 1., 1.);
        r.render(&[invisible], 16., 16., 1., 0., 0.).unwrap();
        r.upload_outline(2, &maximal).unwrap();
        r.remove_outline(2);
        assert_eq!(r.outline_buffer_bytes, 0);
        r.render(&[], 16., 16., 1., 0., 0.).unwrap();
        let retained_count = MAX_OUTLINE_BYTES / (Renderer::pack_outline(&maximal).len() * 16);
        for id in 100..100 + retained_count as u64 {
            r.upload_outline(id, &maximal).unwrap();
        }
        // A new frame resets upload work, but cannot evade the retained budget.
        r.render(&[], 16., 16., 1., 0., 0.).unwrap();
        assert!(
            r.upload_outline(999, &maximal)
                .unwrap_err()
                .contains("budget")
        );
        assert_eq!(r.outlines.len(), retained_count);
        r.upload_outline(100, &edges).unwrap();
        r.upload_outline(999, &maximal).unwrap();
    }
    #[test]
    fn metal_outline_accounting_survives_replacement_failures_removal_and_recovery() {
        let mut r = gpu();
        let small = polygon(&[(0., 0.), (8., 0.), (0., 8.)]);
        let large = [0., -100., 0., 100.].repeat(MAX_OUTLINE_SEGMENTS);
        let small_bytes = Renderer::outline_bytes(&small).unwrap();
        let large_bytes = Renderer::outline_bytes(&large).unwrap();
        r.upload_outline(1, &small).unwrap();
        r.upload_outline(2, &large).unwrap();
        assert_eq!(r.outline_buffer_bytes, small_bytes + large_bytes);
        r.upload_outline(2, &small).unwrap();
        assert_eq!(r.outline_buffer_bytes, small_bytes * 2);
        r.upload_outline(1, &large).unwrap();
        assert_eq!(r.outline_buffer_bytes, small_bytes + large_bytes);

        for id in [1, 3] {
            assert!(r.upload_outline(id, &[f32::NAN; 4]).is_err());
            *r.faults.lock().unwrap() = Some("injected upload fault".into());
            assert!(r.upload_outline(id, &small).is_err());
            assert_eq!(r.outline_buffer_bytes, small_bytes + large_bytes);
            assert!(!r.outlines.contains_key(&3));
        }
        let uploaded = r.outline_upload_bytes;
        r.outline_upload_bytes = MAX_OUTLINE_BYTES;
        assert!(r.upload_outline(1, &small).is_err());
        assert_eq!(r.outline_buffer_bytes, small_bytes + large_bytes);
        r.outline_upload_bytes = uploaded;
        *r.lost.lock().unwrap() = Some("outline accounting recovery".into());
        r.recover().unwrap();
        assert_eq!(r.outline_buffer_bytes, small_bytes + large_bytes);
        assert_eq!(r.outline_upload_bytes, uploaded);
        r.remove_outline(1);
        r.remove_outline(1);
        r.remove_outline(999);
        assert_eq!(r.outline_buffer_bytes, small_bytes);
        r.remove_outline(2);
        assert_eq!(r.outline_buffer_bytes, 0);
        r.upload_outline(1, &large).unwrap();
        assert_eq!(r.outline_buffer_bytes, large_bytes);
        let stats: serde_json::Value = serde_json::from_str(&r.stats()).unwrap();
        assert_eq!(stats["outline_buffer_bytes"], large_bytes);
    }
    #[test]
    fn metal_banded_outlines_match_full_scan_exactly() {
        let mut r = gpu();
        let mut edges = Vec::new();
        for (radius, count, reverse) in [(1., 64, false), (0.65, 48, true)] {
            let points: Vec<_> = (0..count)
                .map(|i| {
                    let angle = i as f32 / count as f32
                        * std::f32::consts::TAU
                        * if reverse { -1. } else { 1. };
                    (
                        16. + radius * 14. * angle.cos(),
                        24. + radius * 22. * angle.sin(),
                    )
                })
                .collect();
            edges.extend(polygon(&points));
        }
        // A long diagonal, horizontal edge and overlapping contour exercise
        // band boundaries as well as edges crossing many rows.
        edges.extend(polygon(&[(1., 1.), (31., 44.), (1., 44.)]));
        r.upload_outline(1, &edges).unwrap();
        let mut full = Renderer::pack_outline(&edges);
        full[0][1] = -1.; // Internal test control: force unindexed full-edge scans.
        r.retain_outline(
            2,
            Renderer::outline(&r.device, &r.outline_layout, edges.clone(), full),
        );
        for (width, height, scale) in [
            (32., 48., 1.),
            (32., 48., 2.),
            (7., 5., 0.5),
            (1., 100., 2.),
        ] {
            let mut command = vector(1, rect(0., 0., width, height), [0., 0., 32., 48.]);
            r.render(&[command], 64., 128., scale, 0., 0.).unwrap();
            let banded = r.capture().unwrap();
            command.texture = 2;
            r.render(&[command], 64., 128., scale, 0., 0.).unwrap();
            let full = r.capture().unwrap();
            assert_eq!(
                banded, full,
                "indexed outline differs for {width}x{height} at {scale}x"
            );
        }
    }
    #[test]
    fn metal_animation_skips_only_identical_submitted_content() {
        let mut r = gpu();
        let commands = [quad(rect(0., 0., 8., 8.), color(1., 0., 0., 1.))];
        let viewport = [8., 8., 0., 0.];
        assert_eq!(
            r.render_with_policy(&commands, viewport, 1., true).unwrap(),
            0
        );
        assert_eq!(
            r.render_with_policy(&commands, viewport, 1., true).unwrap(),
            1
        );
        assert_eq!(r.submissions, 1);
        assert_eq!(r.unchanged_skips, 1);
        // Exposure always presents, even with byte-identical cached commands.
        assert_eq!(r.render(&commands, 8., 8., 1., 0., 0.).unwrap(), 0);
        assert_eq!(r.submissions, 2);
        r.upload(1, 1, 1, 1, &[255]).unwrap();
        assert_eq!(
            r.render_with_policy(&commands, viewport, 1., true).unwrap(),
            0
        );
        r.upload_outline(2, &polygon(&[(0., 0.), (8., 0.), (8., 8.), (0., 8.)]))
            .unwrap();
        assert_eq!(
            r.render_with_policy(&commands, viewport, 1., true).unwrap(),
            0
        );
        let mut changed = commands;
        changed[0].color.a = 0.5;
        assert_eq!(
            r.render_with_policy(&changed, viewport, 1., true).unwrap(),
            0
        );
        assert_eq!(
            r.render_with_policy(&changed, [8., 8., 0., 1.], 1., true)
                .unwrap(),
            0
        );
        assert_eq!(
            r.render_with_policy(&changed, viewport, 2., true).unwrap(),
            0
        );
        r.frame_pending = true; // A skipped/failed acquisition cannot certify pixels.
        assert_eq!(
            r.render_with_policy(&changed, viewport, 2., true).unwrap(),
            0
        );
        *r.lost.lock().unwrap() = Some("animation device loss".into());
        assert_eq!(
            r.render_with_policy(&changed, viewport, 2., true).unwrap(),
            0
        );
        assert_eq!(
            r.render_with_policy(&changed, viewport, 2., true).unwrap(),
            1
        );
    }
    #[test]
    fn metal_outline_preflight_matches_packed_gpu_allocation() {
        let mut r = gpu();
        let cases = [
            polygon(&[(1., 2.), (23., 40.), (3., 41.)]),
            vec![0.; MAX_OUTLINE_SEGMENTS * 4],
            [0., -100., 0., 100.].repeat(MAX_OUTLINE_SEGMENTS),
        ];
        let mut sum = 0;
        for (index, edges) in cases.iter().enumerate() {
            let expected = unsafe { mantle_renderer_outline_bytes(edges.as_ptr(), edges.len()) };
            assert_eq!(expected, Renderer::pack_outline(edges).len() * 16);
            r.upload_outline(index as u64 + 1, edges).unwrap();
            assert_eq!(expected, r.outlines[&(index as u64 + 1)].gpu_bytes);
            sum += expected;
        }
        let stats: serde_json::Value = serde_json::from_str(&r.stats()).unwrap();
        assert_eq!(stats["outline_buffer_bytes"], sum);
        for edges in [
            vec![],
            vec![0.; 3],
            vec![f32::NAN; 4],
            vec![1_000_001.; 4],
            vec![0.; (MAX_OUTLINE_SEGMENTS + 1) * 4],
        ] {
            assert_eq!(
                unsafe { mantle_renderer_outline_bytes(edges.as_ptr(), edges.len()) },
                0
            );
            assert!(r.upload_outline(99, &edges).is_err());
        }
        assert_eq!(
            unsafe { mantle_renderer_outline_bytes(std::ptr::null(), 4) },
            0
        );
    }
    #[test]
    fn metal_vector_ffi_copies_uploads_and_removes_resources() {
        unsafe {
            let handle = mantle_renderer_create(std::ptr::null_mut());
            assert!(!handle.is_null());
            let mut edges = polygon(&[(0., 0.), (8., 0.), (8., 8.), (0., 8.)]);
            assert_eq!(
                mantle_renderer_upload_outline(handle, 7, edges.as_ptr(), edges.len()),
                0
            );
            edges.fill(f32::NAN);
            let command = vector(7, rect(0., 0., 8., 8.), [0., 0., 8., 8.]);
            assert_eq!(
                mantle_renderer_render(handle, &command, 1, 8., 8., 1., 0., 0.),
                0
            );
            let (mut bytes, mut width, mut height) = (std::ptr::null_mut(), 0, 0);
            let length = mantle_renderer_capture(handle, &mut bytes, &mut width, &mut height);
            close(
                pixel(std::slice::from_raw_parts(bytes, length), 8, 4, 4),
                [0, 0, 0, 255],
            );
            mantle_renderer_bytes_free(bytes, length);
            mantle_renderer_remove(handle, 7);
            assert_eq!(
                mantle_renderer_capture(handle, &mut bytes, &mut width, &mut height),
                0
            );
            assert!(bytes.is_null());
            mantle_renderer_destroy(handle);
        }
    }
    /// Opt-in, synchronized CPU+GPU frame latency. Synthetic ring outlines are
    /// reproducible and include counters; this is not an application benchmark.
    #[test]
    #[ignore = "opt-in renderer profiling"]
    fn metal_vector_frame_benchmark() {
        use std::time::Instant;
        let mut r = gpu();
        let mut edges = Vec::new();
        for (radius, count, reverse) in [(1., 64, false), (0.65, 48, true)] {
            let points: Vec<_> = (0..count)
                .map(|i| {
                    let angle = i as f32 / count as f32
                        * std::f32::consts::TAU
                        * if reverse { -1. } else { 1. };
                    (
                        16. + radius * 14. * angle.cos(),
                        24. + radius * 22. * angle.sin(),
                    )
                })
                .collect();
            edges.extend(polygon(&points));
        }
        let mut commands = Vec::new();
        for id in 1..=40 {
            r.upload_outline(id, &edges).unwrap();
            let index = (id - 1) as usize;
            commands.push(vector(
                id,
                rect(
                    (index % 20) as f32 * 36.,
                    (index / 20) as f32 * 52.,
                    32.,
                    48.,
                ),
                [0., 0., 32., 48.],
            ));
        }
        let mut summaries = Vec::new();
        for churn in [false, true] {
            let mut timings = Vec::new();
            for iteration in 0..35 {
                let start = Instant::now();
                if churn {
                    for id in 1..=40 {
                        r.upload_outline(id, &edges).unwrap();
                    }
                }
                r.render(&commands, 900., 650., 2., 0., 0.).unwrap();
                r.device
                    .poll(wgpu::PollType::Wait {
                        submission_index: None,
                        timeout: Some(Duration::from_secs(10)),
                    })
                    .unwrap();
                r.check_fault().unwrap();
                if iteration >= 5 {
                    timings.push(start.elapsed().as_secs_f64() * 1000.);
                }
            }
            timings.sort_by(f64::total_cmp);
            summaries.push(serde_json::json!({"replace_outlines_each_frame":churn,"median_ms":timings[15],"p95_ms":timings[28],"min_ms":timings[0],"max_ms":timings[29]}));
        }
        println!(
            "{}",
            serde_json::json!({"benchmark":"40 rings,112 edges each,32x48 CSS pixels,2x backing,900x650 viewport","frames":30,"timings":summaries,"renderer":serde_json::from_str::<serde_json::Value>(&r.stats()).unwrap()})
        );
    }
    #[test]
    fn metal_ffi_capture_and_stats_ownership() {
        unsafe {
            let handle = mantle_renderer_create(std::ptr::null_mut());
            assert!(!handle.is_null());
            assert_eq!(
                mantle_renderer_render(handle, std::ptr::null(), 0, 4., 4., 1., 0., 0.),
                0
            );
            let (mut bytes, mut width, mut height) = (std::ptr::null_mut(), 0, 0);
            let length = mantle_renderer_capture(handle, &mut bytes, &mut width, &mut height);
            assert_eq!((length, width, height), (64, 4, 4));
            mantle_renderer_bytes_free(bytes, length);
            let stats = mantle_renderer_stats(handle);
            let value: serde_json::Value =
                serde_json::from_slice(std::ffi::CStr::from_ptr(stats).to_bytes()).unwrap();
            assert_eq!(value["submissions"], 2);
            assert_eq!(value["texture_bytes"], 65);
            mantle_renderer_string_free(stats);
            mantle_renderer_destroy(handle);
        }
    }
}
