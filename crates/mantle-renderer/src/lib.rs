//! Bounded, ordered Metal page painter. The C ABI is a trusted native boundary;
//! see macos/MantleRenderer.h for ownership and thread requirements.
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
const COMMAND_BYTES: u64 = 96;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MantleGpuRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MantleGpuColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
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
struct Renderer {
    instance: wgpu::Instance,
    surface: Option<wgpu::Surface<'static>>,
    layer: *mut c_void,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface_format: wgpu::TextureFormat,
    configured: (u32, u32),
    pipeline: wgpu::RenderPipeline,
    capture_pipeline: Option<wgpu::RenderPipeline>,
    texture_layout: wgpu::BindGroupLayout,
    data_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    storage: wgpu::Buffer,
    storage_size: u64,
    data_bind: wgpu::BindGroup,
    dummy: Resource,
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
}

fn create_surface(
    instance: &wgpu::Instance,
    layer: *mut c_void,
) -> Result<Option<wgpu::Surface<'static>>, String> {
    if layer.is_null() {
        return Ok(None);
    }
    #[cfg(target_os = "macos")]
    // SAFETY: the trusted caller guarantees a live CAMetalLayer through destruction.
    unsafe {
        instance
            .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer))
            .map(Some)
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = instance;
        Err("CAMetalLayer rendering requires macOS".into())
    }
}
impl Renderer {
    fn new(layer: *mut c_void) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let surface = create_surface(&instance, layer)?;
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: surface.as_ref(),
            force_fallback_adapter: false,
        }))
        .map_err(|e| format!("Metal adapter: {e}"))?;
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Mantle page renderer"),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            required_limits: wgpu::Limits {
                max_texture_dimension_2d: MAX_SIDE,
                ..Default::default()
            },
            ..Default::default()
        }))
        .map_err(|e| format!("Metal device: {e}"))?;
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
                .ok_or("Metal surface does not support an sRGB format")?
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
            bind_group_layouts: &[Some(&data_layout), Some(&texture_layout)],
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
        let renderer = Self {
            instance,
            surface,
            layer,
            adapter,
            device,
            queue,
            surface_format,
            configured: (0, 0),
            pipeline,
            capture_pipeline,
            texture_layout,
            data_layout,
            sampler,
            uniform,
            storage,
            storage_size,
            data_bind,
            dummy,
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
            let mut replacement =
                Self::new(self.layer).map_err(|e| format!("{loss}; reconstruction failed: {e}"))?;
            replacement.reconstructs = 1;
            replacement.submissions = self.submissions;
            replacement.draw_calls = self.draw_calls;
            for (id, resource) in &self.resources {
                replacement.upload(
                    *id,
                    resource.width,
                    resource.height,
                    resource.kind,
                    &resource.bytes,
                )?;
            }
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
                || c.kind > 2
                || c.color
                    .array()
                    .into_iter()
                    .chain(c.border_color.array())
                    .any(|v| !(0. ..=1.).contains(&v))
            {
                return Err("Invalid GPU command geometry/color".into());
            }
            if c.kind != 0
                && self
                    .resources
                    .get(&c.texture)
                    .is_none_or(|r| r.kind != c.kind)
            {
                return Err(format!("Missing or incompatible GPU texture {}", c.texture));
            }
            if c.kind != 0
                && [c.u0, c.v0, c.u1, c.v1]
                    .iter()
                    .any(|v| !(0. ..=1.).contains(v))
            {
                return Err("Texture UV coordinates must be in [0,1]".into());
            }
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
                    desired_maximum_frame_latency: 1,
                    alpha_mode: wgpu::CompositeAlphaMode::Auto,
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
                    bind_group_layouts: &[Some(&self.data_layout), Some(&self.texture_layout)],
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
                let id = if self.commands[index].kind == 0 {
                    0
                } else {
                    self.commands[index].texture
                };
                let mut end = index + 1;
                while end < self.commands.len()
                    && (if self.commands[end].kind == 0 {
                        0
                    } else {
                        self.commands[end].texture
                    }) == id
                {
                    end += 1;
                }
                let resource = if id == 0 {
                    &self.dummy
                } else {
                    &self.resources[&id]
                };
                pass.set_bind_group(1, &resource.bind, &[]);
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
        self.recover()?;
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
        self.validate(commands)?;
        self.commands = commands.to_vec();
        self.viewport = [width, height, scroll_x, scroll_y];
        self.scale = scale;
        self.pixels = pixels;
        self.prepare();
        if self.surface.is_none() && self.layer.is_null() {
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
                    return Ok(0);
                }
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                    return Ok(1);
                }
                wgpu::CurrentSurfaceTexture::Outdated if attempt == 0 => self.configure(),
                wgpu::CurrentSurfaceTexture::Lost if attempt == 0 => {
                    self.surface = None;
                    self.surface = create_surface(&self.instance, self.layer)?;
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
        let target = if self.headless.is_some() {
            u64::from(self.pixels.0) * u64::from(self.pixels.1) * 4
        } else {
            0
        };
        serde_json::json!({"backend":"Metal","adapter":self.adapter.get_info().name,"submissions":self.submissions,"draw_calls":self.draw_calls,"texture_bytes":textures as u64+1+target,"buffer_bytes":self.storage_size+16,"source_bytes":textures+1,"command_bytes":self.commands.len()*std::mem::size_of::<MantleGpuCommand>(),"texture_count":self.resources.len(),"reconstruction_count":self.reconstructs,"width":self.pixels.0,"height":self.pixels.1,"capture_peak_transient_bytes":self.capture_peak_bytes,"swapchain_bytes_included":false}).to_string()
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
    match catch_unwind(AssertUnwindSafe(|| Renderer::new(layer))) {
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
/// Handle is live and serialized. Removed textures must not be used in a frame.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_renderer_remove(handle: *mut c_void, id: u64) {
    call(handle, |r| {
        r.resources.remove(&id);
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
    use super::*;
    fn gpu() -> Renderer {
        Renderer::new(std::ptr::null_mut()).expect("macOS tests require a real Metal GPU")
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
