//! Render a display list into an RGBA image and encode it as PNG.
//!
//! The target is [`wgpu::TextureFormat::Rgba8UnormSrgb`] when that format can
//! be rendered, so an authored red channel reads back near 255. Paths use the
//! same multisampled layer as an on-screen frame. The output is capped at
//! [`EXPORT_MAX_SIDE`] pixels on a side and [`EXPORT_MAX_PIXELS`] in total.
//!
//! [`render_scene_rgba`] maps `rect` to the top-left of the image. The scene
//! camera is the on-screen view and is not applied: `rect` and `scale` are the
//! export camera. Device pixels are world units times `scale`.

use std::fmt;
use std::sync::{Mutex, MutexGuard};

use rndr_core::{text_engine, Rect, World};
use rndr_paint::{atlas_r8, Affine, Frame, Op, Placed, Scene, ATLAS_H, ATLAS_W};

use crate::images::{self, CpuImage};
use crate::scene::{choose_samples, SceneGpu};

/// Largest width or height [`render_frame_rgba`] will allocate.
pub const EXPORT_MAX_SIDE: u32 = 8192;

/// Largest `width * height` [`render_frame_rgba`] will allocate.
pub const EXPORT_MAX_PIXELS: u32 = 32_000_000;

/// Straight RGBA, top row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbaImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

/// Why an export did not produce an image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportError {
    /// The rounded size is empty, or `scale` is not a positive finite number.
    Empty,
    /// The rounded size exceeds [`EXPORT_MAX_SIDE`] or [`EXPORT_MAX_PIXELS`].
    TooLarge {
        /// Requested width in pixels.
        width: u32,
        /// Requested height in pixels.
        height: u32,
    },
    /// No graphics adapter was available.
    NoAdapter,
    /// The device rejected the target, or the readback did not map.
    Device,
    /// The PNG encoder rejected the buffer.
    Png,
    /// The adapter cannot render or blend this target format.
    Format,
    /// A frame's size does not match the pass asked to read it.
    Mismatch {
        /// Width the pass was built for.
        expected_width: u32,
        /// Height the pass was built for.
        expected_height: u32,
        /// Width of the frame that was passed in.
        width: u32,
        /// Height of the frame that was passed in.
        height: u32,
    },
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "export size is empty"),
            Self::TooLarge { width, height } => {
                write!(f, "export {width}x{height} exceeds the size cap")
            }
            Self::NoAdapter => write!(f, "no graphics adapter"),
            Self::Device => write!(f, "export device or readback failed"),
            Self::Png => write!(f, "png encode failed"),
            Self::Format => write!(f, "export format is not supported"),
            Self::Mismatch {
                expected_width,
                expected_height,
                width,
                height,
            } => write!(
                f,
                "frame {width}x{height} does not match the {expected_width}x{expected_height} pass"
            ),
        }
    }
}

impl std::error::Error for ExportError {}

/// Headless renderer. Reuse one for several exports so pipelines stay compiled.
///
/// Lavapipe faults when several threads create, submit, and destroy wgpu
/// devices at the same time. Every headless export takes one process-wide
/// lock around device creation, submission, and destruction, and the queue is
/// drained before the device is dropped.
pub struct Exporter {
    inner: Option<ExporterGpu>,
}

/// Device resources. Drop order is declaration order: the scene and the atlas
/// textures go first, then the queue waits for idle, then the device, then
/// the instance.
struct ExporterGpu {
    scene: SceneGpu,
    submit_target: Option<([u32; 2], wgpu::Texture, wgpu::TextureView)>,
    format: wgpu::TextureFormat,
    name: String,
    coverage: wgpu::Texture,
    coverage_view: wgpu::TextureView,
    coverage_size: (u32, u32),
    color_tex: wgpu::Texture,
    color_view: wgpu::TextureView,
    color_size: (u32, u32),
    color_format: wgpu::TextureFormat,
    /// Color target and readback buffer for the last exported size.
    /// Reused so a sequence does not allocate a texture and buffer per frame.
    readback: Option<Readback>,
    /// Sampleable targets, one slot per [`FrameFormat`]. Feature `capture`.
    #[cfg(feature = "capture")]
    sample_srgb: Option<SampleTarget>,
    #[cfg(feature = "capture")]
    sample_linear: Option<SampleTarget>,
    /// Pipelines for [`wgpu::TextureFormat::Rgba16Float`]. Feature `capture`.
    #[cfg(feature = "capture")]
    linear: Option<SceneGpu>,
    #[cfg(feature = "capture")]
    adapter: wgpu::Adapter,
    queue: wgpu::Queue,
    device: wgpu::Device,
    /// Kept alive for the device.
    _instance: wgpu::Instance,
}

/// Offscreen target plus the tightly staged readback buffer for one size.
struct Readback {
    size: [u32; 2],
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    buffer: wgpu::Buffer,
}

/// Sampleable color target reused for one [`FrameFormat`].
#[cfg(feature = "capture")]
struct SampleTarget {
    size: [u32; 2],
    format: wgpu::TextureFormat,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    read: wgpu::Buffer,
    stride: u32,
}

/// Which color target [`Exporter::render_frame_texture`] draws into.
///
/// The default export path stays [`FrameFormat::Srgb8`]. [`FrameFormat::Linear16`]
/// stores linear light in [`wgpu::TextureFormat::Rgba16Float`]. The UI target
/// has no depth buffer. [`crate::stage`] is the pass that has one.
#[cfg(feature = "capture")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameFormat {
    /// [`wgpu::TextureFormat::Rgba8UnormSrgb`] when the adapter can blend it,
    /// otherwise [`wgpu::TextureFormat::Rgba8Unorm`]. Same choice as
    /// [`Exporter::render_frame`].
    Srgb8,
    /// Linear [`wgpu::TextureFormat::Rgba16Float`]. Authored sRGB is decoded.
    /// Readback encodes back to 8-bit sRGB.
    Linear16,
}

/// GPU image a caller can sample. The exporter also keeps this texture and
/// reuses it for the next frame of the same size and format. The clone stays
/// valid after that reuse; do not sample it while a later export is writing
/// the same texture. Commands on the exporter's queue are ordered, so a later
/// pass on that queue sees this frame.
///
/// Texels are premultiplied. Red, green, and blue are already scaled by
/// coverage, and alpha is coverage. Sample them that way.
#[cfg(feature = "capture")]
#[derive(Clone, Debug)]
pub struct FrameTexture {
    /// Color target. [`wgpu::TextureUsages::TEXTURE_BINDING`] is set.
    pub texture: wgpu::Texture,
    /// Default view of [`Self::texture`].
    pub view: wgpu::TextureView,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// [`Self::texture`]'s format.
    pub format: wgpu::TextureFormat,
}

/// Linear RGBA from a [`FrameFormat::Linear16`] target, row by row.
///
/// Channels are premultiplied, which is the compositing contract: sample,
/// blend, and store `rgb * a` with `a` as coverage. Red, green, and blue are
/// linear light. This is not an sRGB byte image.
#[cfg(feature = "capture")]
#[derive(Clone, Debug, PartialEq)]
pub struct LinearImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` finite channels, or NaN if a half was NaN.
    pub rgba: Vec<f32>,
}

/// Usual limit for [`max_channel_delta`] when an sRGB readback of a linear
/// target is compared with a native 8-bit export. Pass a different limit at
/// the comparison when a scene needs a wider or tighter gate.
#[cfg(feature = "capture")]
pub const DEFAULT_CHANNEL_TOLERANCE: u8 = 8;

/// Largest absolute difference between matching channels, or `None` when the
/// images differ in size. Compare the result with [`DEFAULT_CHANNEL_TOLERANCE`]
/// or with a limit the caller chose.
#[cfg(feature = "capture")]
pub fn max_channel_delta(left: &RgbaImage, right: &RgbaImage) -> Option<u8> {
    if left.width != right.width
        || left.height != right.height
        || left.rgba.len() != right.rgba.len()
    {
        return None;
    }
    Some(
        left.rgba
            .iter()
            .zip(&right.rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0),
    )
}

pub(crate) fn headless_gpu_lock() -> MutexGuard<'static, ()> {
    static HEADLESS: Mutex<()> = Mutex::new(());
    HEADLESS.lock().unwrap_or_else(|err| err.into_inner())
}

impl Exporter {
    /// Open a device with no window. Fails with [`ExportError::NoAdapter`] when
    /// the process has no graphics adapter.
    pub fn new() -> Result<Self, ExportError> {
        let _guard = headless_gpu_lock();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: None,
            ..Default::default()
        }))
        .map_err(|_| ExportError::NoAdapter)?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("export"),
            ..Default::default()
        }))
        .map_err(|_| ExportError::Device)?;
        let format = export_format(&adapter);
        let samples = choose_samples(&adapter, format);
        let scene = SceneGpu::new(device.clone(), queue.clone(), format, samples);
        let color_format = if format.is_srgb() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let (coverage, coverage_view) = atlas_texture(&device, 1, 1, wgpu::TextureFormat::R8Unorm);
        let (color_tex, color_view) = atlas_texture(&device, 1, 1, color_format);
        let name = adapter.get_info().name;
        Ok(Self {
            inner: Some(ExporterGpu {
                scene,
                submit_target: None,
                format,
                name,
                coverage,
                coverage_view,
                coverage_size: (1, 1),
                color_tex,
                color_view,
                color_size: (1, 1),
                color_format,
                readback: None,
                #[cfg(feature = "capture")]
                sample_srgb: None,
                #[cfg(feature = "capture")]
                sample_linear: None,
                #[cfg(feature = "capture")]
                linear: None,
                #[cfg(feature = "capture")]
                adapter,
                queue,
                device,
                _instance: instance,
            }),
        })
    }

    /// Adapter name, for a benchmark line.
    pub fn adapter_name(&self) -> &str {
        self.inner
            .as_ref()
            .map(|gpu| gpu.name.as_str())
            .unwrap_or("")
    }

    fn gpu(&mut self) -> &mut ExporterGpu {
        self.inner.as_mut().expect("exporter still open")
    }

    /// Draw `frame` at `scale` device pixels per logical point.
    ///
    /// `world` supplies decoded images and glyph atlases. Pass `None` for a
    /// frame that has neither. The CPU image copies are left in place.
    pub fn render_frame(
        &mut self,
        world: Option<&World>,
        frame: &Frame,
        width: u32,
        height: u32,
        scale: f32,
    ) -> Result<RgbaImage, ExportError> {
        let _guard = headless_gpu_lock();
        check_size(width, height)?;
        if let Some(world) = world {
            self.sync_atlases(world);
        }
        let images = world.map(images::pending).unwrap_or_default();
        let budget = world
            .map(images::budget_of)
            .unwrap_or(images::IMAGE_BUDGET_DEFAULT);
        self.draw(world, frame, &images, budget, width, height, scale)
    }

    /// Encode and submit a diagnostic frame without CPU pixel readback.
    ///
    /// Reuses the target at unchanged size. This is a CPU encode/submit probe,
    /// not GPU timing or native presentation. It does not wait for GPU completion;
    /// call [`Self::wait_submitted`] outside a timed sample batch. Atlas sync and
    /// ordinary effect captures still occur, preserving the normal paint order.
    pub fn submit_frame(
        &mut self,
        world: Option<&World>,
        frame: &Frame,
        width: u32,
        height: u32,
        scale: f32,
    ) -> Result<(), ExportError> {
        let _guard = headless_gpu_lock();
        check_size(width, height)?;
        if let Some(world) = world {
            self.sync_atlases(world);
        }
        let images = world.map(images::pending).unwrap_or_default();
        let budget = world
            .map(images::budget_of)
            .unwrap_or(images::IMAGE_BUDGET_DEFAULT);
        let gpu = self.gpu();
        if gpu
            .submit_target
            .as_ref()
            .is_none_or(|t| t.0 != [width, height])
        {
            let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("submit-only-diagnostic"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: gpu.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            gpu.submit_target = Some(([width, height], texture, view));
        }
        let (_, texture, view) = gpu.submit_target.as_ref().unwrap();
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("submit-only-diagnostic"),
            });
        gpu.scene.render(
            &mut encoder,
            view,
            Some(texture),
            frame,
            &images,
            budget,
            &gpu.coverage_view,
            &gpu.color_view,
            width,
            height,
            scale,
            wgpu::Color::TRANSPARENT,
            world,
        );
        gpu.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    /// Wait for submitted diagnostic work, without mapping or reading pixels.
    pub fn wait_submitted(&mut self) -> Result<(), ExportError> {
        let _guard = headless_gpu_lock();
        self.gpu()
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|_| ExportError::Device)?;
        Ok(())
    }

    /// Capture-only resource isolation: never reuse stale image IDs, and never
    /// report success if the ordinary cache budget omitted/evicted a used image.
    #[cfg(feature = "observe")]
    pub(crate) fn render_capture_frame(
        &mut self,
        world: &World,
        frame: &Frame,
        width: u32,
        height: u32,
        scale: f32,
    ) -> Result<Option<RgbaImage>, ExportError> {
        let _guard = headless_gpu_lock();
        check_size(width, height)?;
        let ids: Vec<_> = frame
            .draws
            .iter()
            .filter_map(|draw| match &draw.op {
                Op::Image(image) => Some(image.id),
                _ => None,
            })
            .collect();
        let images: Vec<_> = images::pending(world)
            .into_iter()
            .filter(|(id, _)| ids.contains(id))
            .collect();
        if ids
            .iter()
            .any(|id| !images.iter().any(|(available, _)| available == id))
        {
            return Ok(None);
        }
        self.sync_atlases(world);
        self.gpu().scene.reset_capture_images();
        let image = self.draw(
            Some(world),
            frame,
            &images,
            images::budget_of(world),
            width,
            height,
            scale,
        )?;
        Ok(self.gpu().scene.has_capture_images(&ids).then_some(image))
    }

    /// Draw `scene` so `rect`'s top-left is the image origin.
    ///
    /// `scale` is device pixels per world unit. The scene camera is not
    /// applied.
    pub fn render_scene(
        &mut self,
        world: &World,
        scene: &Scene,
        rect: Rect,
        scale: f32,
    ) -> Result<RgbaImage, ExportError> {
        let (width, height) = pixel_size(rect, scale)?;
        let frame = frame_for_rect(scene, rect);
        self.render_frame(Some(world), &frame, width, height, scale)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        world: Option<&World>,
        frame: &Frame,
        images: &[(u64, CpuImage)],
        budget: u64,
        width: u32,
        height: u32,
        scale: f32,
    ) -> Result<RgbaImage, ExportError> {
        self.ensure_readback(width, height);
        let image = self.copy_readback(world, frame, images, budget, width, height, scale);
        if image.is_err() {
            // Drop a target that failed mid-map so the next export allocates
            // a fresh one, matching a per-frame target that went out of scope.
            self.gpu().readback = None;
        }
        image
    }

    fn ensure_readback(&mut self, width: u32, height: u32) {
        let gpu = self.gpu();
        if gpu
            .readback
            .as_ref()
            .is_some_and(|readback| readback.size == [width, height])
        {
            return;
        }
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("export"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: gpu.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let padded = row_stride(width);
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("export-read"),
            size: u64::from(padded) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        gpu.readback = Some(Readback {
            size: [width, height],
            texture,
            view,
            buffer,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn copy_readback(
        &mut self,
        world: Option<&World>,
        frame: &Frame,
        images: &[(u64, CpuImage)],
        budget: u64,
        width: u32,
        height: u32,
        scale: f32,
    ) -> Result<RgbaImage, ExportError> {
        let gpu = self.gpu();
        let readback = gpu.readback.as_ref().expect("readback");
        let texture = &readback.texture;
        let view = &readback.view;
        let buffer = &readback.buffer;
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("export"),
            });
        gpu.scene.render(
            &mut encoder,
            view,
            Some(texture),
            frame,
            images,
            budget,
            &gpu.coverage_view,
            &gpu.color_view,
            width,
            height,
            scale,
            wgpu::Color::TRANSPARENT,
            world,
        );
        let padded = row_stride(width);
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue.submit(Some(encoder.finish()));
        let slice = buffer.slice(..);
        let (send, recv) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
        if gpu
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .is_err()
        {
            return Err(ExportError::Device);
        }
        recv.recv()
            .map_err(|_| ExportError::Device)?
            .map_err(|_| ExportError::Device)?;
        let mapped = match slice.get_mapped_range() {
            Ok(mapped) => mapped,
            Err(_) => {
                buffer.unmap();
                return Err(ExportError::Device);
            }
        };
        let mut rgba = vec![0u8; width as usize * height as usize * 4];
        let row = width as usize * 4;
        let stride = padded as usize;
        for y in 0..height as usize {
            let from = y * stride;
            let to = y * row;
            rgba[to..to + row].copy_from_slice(&mapped[from..from + row]);
        }
        drop(mapped);
        buffer.unmap();
        Ok(RgbaImage {
            width,
            height,
            rgba,
        })
    }

    /// Device used for headless exports.
    ///
    /// Do not submit on it at the same time as an export method. Those methods
    /// take the process-wide headless lock; this accessor does not.
    #[cfg(feature = "capture")]
    pub fn device(&self) -> &wgpu::Device {
        &self.inner.as_ref().expect("exporter still open").device
    }

    /// Queue used for headless exports. See [`Self::device`].
    #[cfg(feature = "capture")]
    pub fn queue(&self) -> &wgpu::Queue {
        &self.inner.as_ref().expect("exporter still open").queue
    }

    /// Adapter that backs [`Self::device`]. Feature `capture`.
    #[cfg(feature = "capture")]
    pub(crate) fn adapter(&self) -> &wgpu::Adapter {
        &self.inner.as_ref().expect("exporter still open").adapter
    }

    /// Draw `frame` into a sampleable texture.
    ///
    /// `format` selects the 8-bit export target or linear half-float. The
    /// texture is reused when the size and format are unchanged. `scale` is
    /// device pixels per logical point, matching [`Self::render_frame`].
    #[cfg(feature = "capture")]
    pub fn render_frame_texture(
        &mut self,
        world: Option<&World>,
        frame: &Frame,
        width: u32,
        height: u32,
        scale: f32,
        format: FrameFormat,
    ) -> Result<FrameTexture, ExportError> {
        let _guard = headless_gpu_lock();
        check_size(width, height)?;
        let gpu_format = self.prepare_format(format)?;
        if let Some(world) = world {
            self.sync_atlases(world);
        }
        let images = world.map(images::pending).unwrap_or_default();
        let budget = world
            .map(images::budget_of)
            .unwrap_or(images::IMAGE_BUDGET_DEFAULT);
        self.paint_sample(world, frame, &images, budget, width, height, scale, format)?;
        let gpu = self.gpu();
        let sample = match format {
            FrameFormat::Srgb8 => gpu.sample_srgb.as_ref(),
            FrameFormat::Linear16 => gpu.sample_linear.as_ref(),
        }
        .expect("sample target");
        debug_assert_eq!(sample.format, gpu_format);
        Ok(FrameTexture {
            texture: sample.texture.clone(),
            view: sample.view.clone(),
            width,
            height,
            format: sample.format,
        })
    }

    /// Copy `texture` into an 8-bit [`RgbaImage`].
    ///
    /// An 8-bit target is copied as stored. A [`FrameFormat::Linear16`] target
    /// is encoded with the sRGB transfer, one channel at a time, and alpha is
    /// scaled by 255. That matches the hardware encode of the default target
    /// within half-float precision. The texture must be one this exporter
    /// still holds.
    #[cfg(feature = "capture")]
    pub fn read_frame_texture(&mut self, texture: &FrameTexture) -> Result<RgbaImage, ExportError> {
        let _guard = headless_gpu_lock();
        self.copy_sample(texture)?;
        let gpu = self.gpu();
        let sample = [gpu.sample_srgb.as_ref(), gpu.sample_linear.as_ref()]
            .into_iter()
            .flatten()
            .find(|sample| sample.texture == texture.texture)
            .ok_or(ExportError::Device)?;
        let bytes = map_buffer(&gpu.device, &sample.read)?;
        let image = if sample.format == wgpu::TextureFormat::Rgba16Float {
            decode_linear_image(texture.width, texture.height, sample.stride, &bytes).0
        } else {
            unpack_rgba8(texture.width, texture.height, sample.stride, &bytes)
        };
        Ok(image)
    }

    /// Copy a [`FrameFormat::Linear16`] target as linear `f32` channels.
    ///
    /// Red, green, and blue are linear. Alpha is coverage. Values stay
    /// premultiplied, which is how the renderer blends.
    #[cfg(feature = "capture")]
    pub fn read_linear(&mut self, texture: &FrameTexture) -> Result<LinearImage, ExportError> {
        if texture.format != wgpu::TextureFormat::Rgba16Float {
            return Err(ExportError::Format);
        }
        let _guard = headless_gpu_lock();
        self.copy_sample(texture)?;
        let gpu = self.gpu();
        let sample = gpu
            .sample_linear
            .as_ref()
            .filter(|sample| sample.texture == texture.texture)
            .ok_or(ExportError::Device)?;
        let bytes = map_buffer(&gpu.device, &sample.read)?;
        let (_, linear) = decode_linear_image(texture.width, texture.height, sample.stride, &bytes);
        Ok(linear)
    }

    #[cfg(feature = "capture")]
    fn copy_sample(&mut self, texture: &FrameTexture) -> Result<(), ExportError> {
        let gpu = self.gpu();
        let sample = [gpu.sample_srgb.as_ref(), gpu.sample_linear.as_ref()]
            .into_iter()
            .flatten()
            .find(|sample| sample.texture == texture.texture)
            .ok_or(ExportError::Device)?;
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("export-sample-read"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &sample.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &sample.read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(sample.stride),
                    rows_per_image: Some(texture.height),
                },
            },
            wgpu::Extent3d {
                width: texture.width,
                height: texture.height,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    #[cfg(feature = "capture")]
    fn prepare_format(&mut self, format: FrameFormat) -> Result<wgpu::TextureFormat, ExportError> {
        let gpu = self.gpu();
        match format {
            FrameFormat::Srgb8 => Ok(gpu.format),
            FrameFormat::Linear16 => {
                if !gpu.format.is_srgb() {
                    return Err(ExportError::Format);
                }
                let float = wgpu::TextureFormat::Rgba16Float;
                let features = gpu.adapter.get_texture_format_features(float);
                let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::TEXTURE_BINDING;
                if !features
                    .flags
                    .contains(wgpu::TextureFormatFeatureFlags::BLENDABLE)
                    || !features.allowed_usages.contains(usage)
                {
                    return Err(ExportError::Format);
                }
                if gpu.linear.is_none() {
                    let samples = choose_samples(&gpu.adapter, float);
                    let scene =
                        SceneGpu::new(gpu.device.clone(), gpu.queue.clone(), float, samples);
                    gpu.linear = Some(scene);
                }
                Ok(float)
            }
        }
    }

    #[cfg(feature = "capture")]
    fn ensure_sample(
        &mut self,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Result<(), ExportError> {
        let gpu = self.gpu();
        let slot = if format == wgpu::TextureFormat::Rgba16Float {
            &mut gpu.sample_linear
        } else {
            &mut gpu.sample_srgb
        };
        if slot
            .as_ref()
            .is_some_and(|sample| sample.size == [width, height] && sample.format == format)
        {
            return Ok(());
        }
        let bpp: u32 = if format == wgpu::TextureFormat::Rgba16Float {
            8
        } else {
            4
        };
        let stride = aligned_row(width.saturating_mul(bpp));
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("export-sample"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let read = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("export-sample-read"),
            size: u64::from(stride) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        *slot = Some(SampleTarget {
            size: [width, height],
            format,
            texture,
            view,
            read,
            stride,
        });
        Ok(())
    }

    #[cfg(feature = "capture")]
    #[allow(clippy::too_many_arguments)]
    fn paint_sample(
        &mut self,
        world: Option<&World>,
        frame: &Frame,
        images: &[(u64, CpuImage)],
        budget: u64,
        width: u32,
        height: u32,
        scale: f32,
        format: FrameFormat,
    ) -> Result<(), ExportError> {
        let gpu_format = match format {
            FrameFormat::Srgb8 => self.gpu().format,
            FrameFormat::Linear16 => wgpu::TextureFormat::Rgba16Float,
        };
        self.ensure_sample(width, height, gpu_format)?;
        let gpu = self.gpu();
        let linear = matches!(format, FrameFormat::Linear16);
        let sample = if linear {
            gpu.sample_linear.as_ref()
        } else {
            gpu.sample_srgb.as_ref()
        }
        .expect("sample target");
        let view = &sample.view;
        let texture = &sample.texture;
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("export-sample"),
            });
        if linear {
            gpu.linear.as_mut().expect("linear scene").render(
                &mut encoder,
                view,
                Some(texture),
                frame,
                images,
                budget,
                &gpu.coverage_view,
                &gpu.color_view,
                width,
                height,
                scale,
                wgpu::Color::TRANSPARENT,
                world,
            );
        } else {
            gpu.scene.render(
                &mut encoder,
                view,
                Some(texture),
                frame,
                images,
                budget,
                &gpu.coverage_view,
                &gpu.color_view,
                width,
                height,
                scale,
                wgpu::Color::TRANSPARENT,
                world,
            );
        }
        gpu.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    fn sync_atlases(&mut self, world: &World) {
        let engine = text_engine(world);
        if let Some(atlas) = engine.coverage_atlas() {
            self.ensure_coverage(atlas.width, atlas.height, &atlas.r8);
        } else {
            let pixels = atlas_r8();
            self.ensure_coverage(ATLAS_W, ATLAS_H, &pixels);
        }
        if let Some(atlas) = engine.color_atlas() {
            if atlas.width > 0 && atlas.height > 0 {
                self.ensure_color(atlas.width, atlas.height, &atlas.rgba);
            }
        }
    }

    fn ensure_coverage(&mut self, width: u32, height: u32, pixels: &[u8]) {
        let width = width.max(1);
        let height = height.max(1);
        let gpu = self.gpu();
        if gpu.coverage_size != (width, height) {
            let (texture, view) =
                atlas_texture(&gpu.device, width, height, wgpu::TextureFormat::R8Unorm);
            gpu.coverage = texture;
            gpu.coverage_view = view;
            gpu.coverage_size = (width, height);
        }
        write_atlas(&gpu.queue, &gpu.coverage, width, height, 1, pixels);
    }

    fn ensure_color(&mut self, width: u32, height: u32, pixels: &[u8]) {
        let width = width.max(1);
        let height = height.max(1);
        let gpu = self.gpu();
        if gpu.color_size != (width, height) {
            let (texture, view) = atlas_texture(&gpu.device, width, height, gpu.color_format);
            gpu.color_tex = texture;
            gpu.color_view = view;
            gpu.color_size = (width, height);
        }
        write_atlas(&gpu.queue, &gpu.color_tex, width, height, 4, pixels);
    }
}

impl Drop for Exporter {
    fn drop(&mut self) {
        let _guard = headless_gpu_lock();
        let Some(inner) = self.inner.take() else {
            return;
        };
        let _ = inner.device.poll(wgpu::PollType::wait_indefinitely());
        drop(inner);
    }
}

/// Draw `frame` with a fresh device. Prefer [`Exporter`] for more than one image.
pub fn render_frame_rgba(
    world: Option<&World>,
    frame: &Frame,
    width: u32,
    height: u32,
    scale: f32,
) -> Result<RgbaImage, ExportError> {
    check_size(width, height)?;
    Exporter::new()?.render_frame(world, frame, width, height, scale)
}

/// Draw `scene` with a fresh device. See [`Exporter::render_scene`].
pub fn render_scene_rgba(
    world: &World,
    scene: &Scene,
    rect: Rect,
    scale: f32,
) -> Result<RgbaImage, ExportError> {
    let (width, height) = pixel_size(rect, scale)?;
    let frame = frame_for_rect(scene, rect);
    render_frame_rgba(Some(world), &frame, width, height, scale)
}

/// Encode `image` as an 8-bit RGBA PNG.
pub fn encode_png(image: &RgbaImage) -> Result<Vec<u8>, ExportError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|_| ExportError::Png)?;
    writer
        .write_image_data(&image.rgba)
        .map_err(|_| ExportError::Png)?;
    drop(writer);
    Ok(out)
}

fn export_format(adapter: &wgpu::Adapter) -> wgpu::TextureFormat {
    let srgb = wgpu::TextureFormat::Rgba8UnormSrgb;
    let flags = adapter.get_texture_format_features(srgb).flags;
    if flags.contains(wgpu::TextureFormatFeatureFlags::BLENDABLE) {
        srgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    }
}

fn atlas_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("export-atlas"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn write_atlas(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    bpp: u32,
    pixels: &[u8],
) {
    let need = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(bpp as usize);
    if pixels.len() < need || need == 0 {
        return;
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &pixels[..need],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * bpp),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

fn frame_for_rect(scene: &Scene, rect: Rect) -> Frame {
    let shift = Affine::translate(-rect.x, -rect.y);
    let mut draws = Vec::with_capacity(scene.commands.len() + 2);
    draws.push(Placed {
        z: 0,
        op: Op::PushTransform(shift),
    });
    for op in &scene.commands {
        draws.push(Placed {
            z: 0,
            op: op.clone(),
        });
    }
    draws.push(Placed {
        z: 0,
        op: Op::PopTransform,
    });
    Frame {
        quads: Vec::new(),
        slots: Vec::new(),
        draws,
    }
}

fn pixel_size(rect: Rect, scale: f32) -> Result<(u32, u32), ExportError> {
    if !scale.is_finite() || scale <= 0.0 || !rect.w.is_finite() || !rect.h.is_finite() {
        return Err(ExportError::Empty);
    }
    let width = rect.w * scale;
    let height = rect.h * scale;
    if !(1.0..u32::MAX as f32).contains(&width) || !(1.0..u32::MAX as f32).contains(&height) {
        return Err(ExportError::Empty);
    }
    let width = width.round() as u32;
    let height = height.round() as u32;
    check_size(width, height)?;
    Ok((width, height))
}

pub(crate) fn check_size(width: u32, height: u32) -> Result<(), ExportError> {
    if width == 0 || height == 0 {
        return Err(ExportError::Empty);
    }
    let pixels = u64::from(width) * u64::from(height);
    if width > EXPORT_MAX_SIDE || height > EXPORT_MAX_SIDE || pixels > u64::from(EXPORT_MAX_PIXELS)
    {
        return Err(ExportError::TooLarge { width, height });
    }
    Ok(())
}

fn row_stride(width: u32) -> u32 {
    aligned_row(width.saturating_mul(4))
}

pub(crate) fn aligned_row(bytes: u32) -> u32 {
    bytes.div_ceil(256) * 256
}

#[cfg(feature = "capture")]
pub(crate) fn map_buffer(
    device: &wgpu::Device,
    buffer: &wgpu::Buffer,
) -> Result<Vec<u8>, ExportError> {
    let slice = buffer.slice(..);
    let (send, recv) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = send.send(result);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|_| ExportError::Device)?;
    recv.recv()
        .map_err(|_| ExportError::Device)?
        .map_err(|_| ExportError::Device)?;
    let mapped = match slice.get_mapped_range() {
        Ok(mapped) => mapped,
        Err(_) => {
            buffer.unmap();
            return Err(ExportError::Device);
        }
    };
    let bytes = mapped.to_vec();
    drop(mapped);
    buffer.unmap();
    Ok(bytes)
}

#[cfg(feature = "capture")]
fn unpack_rgba8(width: u32, height: u32, stride: u32, bytes: &[u8]) -> RgbaImage {
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    let row = width as usize * 4;
    let stride = stride as usize;
    for y in 0..height as usize {
        let from = y * stride;
        let to = y * row;
        rgba[to..to + row].copy_from_slice(&bytes[from..from + row]);
    }
    RgbaImage {
        width,
        height,
        rgba,
    }
}

#[cfg(feature = "capture")]
pub(crate) fn decode_linear_image(
    width: u32,
    height: u32,
    stride: u32,
    bytes: &[u8],
) -> (RgbaImage, LinearImage) {
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    let mut linear = Vec::with_capacity(width as usize * height as usize * 4);
    let stride = stride as usize;
    for y in 0..height as usize {
        let row = &bytes[y * stride..y * stride + width as usize * 8];
        for x in 0..width as usize {
            let channels = [
                f16_to_f32(u16::from_le_bytes([row[x * 8], row[x * 8 + 1]])),
                f16_to_f32(u16::from_le_bytes([row[x * 8 + 2], row[x * 8 + 3]])),
                f16_to_f32(u16::from_le_bytes([row[x * 8 + 4], row[x * 8 + 5]])),
                f16_to_f32(u16::from_le_bytes([row[x * 8 + 6], row[x * 8 + 7]])),
            ];
            let pixel = (y * width as usize + x) * 4;
            for (channel, value) in channels.into_iter().enumerate() {
                linear.push(value);
                rgba[pixel + channel] = if channel == 3 {
                    quantize_coverage(value)
                } else {
                    quantize_srgb(value)
                };
            }
        }
    }
    (
        RgbaImage {
            width,
            height,
            rgba,
        },
        LinearImage {
            width,
            height,
            rgba: linear,
        },
    )
}

#[cfg(feature = "capture")]
fn quantize_srgb(linear: f32) -> u8 {
    if !linear.is_finite() {
        return 0;
    }
    let encoded = linear_channel_to_srgb(linear.clamp(0.0, 1.0));
    (encoded * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Encode one linear channel to sRGB. Inverse of [`crate::color::srgb_channel_to_linear`].
#[cfg(feature = "capture")]
fn linear_channel_to_srgb(linear: f32) -> f32 {
    if linear <= 0.0031308 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(feature = "capture")]
fn quantize_coverage(alpha: f32) -> u8 {
    if !alpha.is_finite() {
        return 0;
    }
    (alpha.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// IEEE-754 binary16 to binary32.
#[cfg(feature = "capture")]
fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) & 1) as u32;
    let exp = ((bits >> 10) & 0x1f) as i32;
    let frac = (bits & 0x3ff) as u32;
    let out = if exp == 0 {
        if frac == 0 {
            sign << 31
        } else {
            let mut mantissa = frac;
            let mut exponent = -14;
            while mantissa & 0x400 == 0 {
                mantissa <<= 1;
                exponent -= 1;
            }
            mantissa &= 0x3ff;
            (sign << 31) | (((exponent + 127) as u32) << 23) | (mantissa << 13)
        }
    } else if exp == 31 {
        (sign << 31) | (0xff << 23) | (frac << 13)
    } else {
        (sign << 31) | (((exp - 15 + 127) as u32) << 23) | (frac << 13)
    };
    f32::from_bits(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_opacity_group_stays_small_as_the_viewport_grows() {
        use rndr_core::{set_parent, App, Color, Layout, Opacity, Size, Viewport};
        let mut exporter = Exporter::new().expect("graphics adapter");
        for (w, h) in [(600, 400), (1000, 700)] {
            let mut app = App::new();
            app.world_mut()
                .insert_resource(Viewport::new(w as f32, h as f32));
            let root = app.world_mut().spawn((
                Layout {
                    width: Size::Px(w as f32),
                    height: Size::Px(h as f32),
                    padding: 32.5,
                    ..Layout::row()
                },
                Color::rgb(1.0, 1.0, 1.0),
            ));
            let faded = app.world_mut().spawn((
                Layout {
                    width: Size::Px(120.0),
                    height: Size::Px(120.0),
                    ..Layout::row()
                },
                Color::rgb(1.0, 0.0, 0.0),
                Opacity(0.5),
            ));
            set_parent(app.world_mut(), faded, root);
            let frame = rndr_paint::frame(&mut app);
            let image = exporter
                .render_frame(Some(app.world()), &frame, w * 2, h * 2, 2.0)
                .expect("render");
            let pixel = |x: u32, y: u32| {
                let offset = ((y * image.width + x) * 4) as usize;
                <[u8; 4]>::try_from(&image.rgba[offset..offset + 4]).unwrap()
            };
            let [r, g, b, a] = pixel(100, 100);
            assert!(r > 245 && (120..205).contains(&g) && g == b && a == 255);
            for (x, y) in [(10, 10), (60, 100), (100, 60), (310, 100), (100, 310)] {
                assert_eq!(pixel(x, y), [255; 4], "outside the layer at {x}, {y}");
            }
            // One 240×240 texture with a one-pixel guard on every side,
            // resolved color plus up to 4× MSAA color. No stencil or spares.
            let bytes = exporter.gpu().scene.pool_bytes();
            assert!(
                bytes > 0 && bytes <= 242 * 242 * (4 + 16),
                "pool held {bytes} bytes"
            );
        }
    }

    /// A window resize asks for a new layer size every frame. The pool keeps
    /// only a bounded spare set, not one target per size it has seen.
    #[test]
    fn resizing_does_not_keep_a_layer_target_per_size() {
        use rndr_core::{set_parent, App, Color, Layout, Opacity, Size, Transform, Viewport};
        let mut exporter = match Exporter::new() {
            Ok(exporter) => exporter,
            Err(ExportError::NoAdapter) => panic!("no graphics adapter"),
            Err(err) => panic!("{err}"),
        };
        let mut most = 0;
        for step in 0..30u32 {
            let (w, h) = (600.0 + step as f32 * 7.0, 400.0 + step as f32 * 5.0);
            let mut app = App::new();
            app.world_mut().insert_resource(Viewport::new(w, h));
            let root = app.world_mut().spawn((
                Layout {
                    width: Size::Px(w),
                    height: Size::Px(h),
                    ..Layout::row()
                },
                Color::rgb(1.0, 1.0, 1.0),
            ));
            let faded = app.world_mut().spawn((
                Layout {
                    width: Size::Px(120.0),
                    height: Size::Px(120.0),
                    ..Layout::row()
                },
                Color::rgb(1.0, 0.0, 0.0),
            ));
            set_parent(app.world_mut(), faded, root);
            app.world_mut().insert(faded, Opacity(0.5));
            // A post-raster transform still takes the viewport-sized path.
            app.world_mut()
                .insert(faded, Transform::translate(1.0, 0.0));
            let frame = rndr_paint::frame(&mut app);
            exporter
                .render_frame(Some(app.world()), &frame, w as u32 * 2, h as u32 * 2, 2.0)
                .expect("render");
            most = most.max(exporter.gpu().scene.pool_bytes());
        }
        // The largest frame's layer: resolved color and up to 4× MSAA color.
        let layer = 803 * 2 * 545 * 2 * (4 + 16) as u64;
        assert!(
            most <= crate::scene::POOL_SPARE_BYTES + layer,
            "pool held {most} bytes"
        );
    }

    #[test]
    fn rejects_an_oversized_export() {
        let err = pixel_size(
            Rect {
                x: 0.0,
                y: 0.0,
                w: 9000.0,
                h: 16.0,
            },
            1.0,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            ExportError::TooLarge {
                width: 9000,
                height: 16
            }
        ));
        let err = pixel_size(
            Rect {
                x: 0.0,
                y: 0.0,
                w: 8192.0,
                h: 8192.0,
            },
            1.0,
        )
        .unwrap_err();
        assert!(matches!(err, ExportError::TooLarge { .. }));
        let err = pixel_size(
            Rect {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 0.0,
            },
            1.0,
        )
        .unwrap_err();
        assert_eq!(err, ExportError::Empty);
    }

    #[test]
    fn reused_readback_matches_a_fresh_device() {
        use rndr_core::{App, Color, Layout, Size, Viewport};
        let mut app = App::new();
        app.world_mut().insert_resource(Viewport::new(32.0, 24.0));
        app.world_mut().spawn((
            Layout {
                width: Size::Px(32.0),
                height: Size::Px(24.0),
                ..Layout::row()
            },
            Color::rgb(1.0, 0.0, 0.0),
        ));
        let frame = rndr_paint::frame(&mut app);
        let mut exporter = Exporter::new().expect("graphics adapter");
        let first = exporter
            .render_frame(Some(app.world()), &frame, 32, 24, 1.0)
            .expect("first");
        let second = exporter
            .render_frame(Some(app.world()), &frame, 32, 24, 1.0)
            .expect("reused");
        assert_eq!(first, second);
        let wide = exporter
            .render_frame(Some(app.world()), &frame, 40, 24, 1.0)
            .expect("resized");
        assert_eq!((wide.width, wide.height), (40, 24));
        let again = exporter
            .render_frame(Some(app.world()), &frame, 32, 24, 1.0)
            .expect("restored");
        assert_eq!(first, again);
        let fresh = Exporter::new()
            .expect("graphics adapter")
            .render_frame(Some(app.world()), &frame, 32, 24, 1.0)
            .expect("fresh");
        assert_eq!(first, fresh);
        let offset = (12 * first.width + 16) as usize * 4;
        assert!(first.rgba[offset] > 200, "center pixel was not red");
    }

    #[cfg(feature = "capture")]
    #[test]
    fn sample_texture_matches_the_byte_export() {
        use rndr_core::{App, Color, Layout, Size, Viewport};
        let mut app = App::new();
        app.world_mut().insert_resource(Viewport::new(32.0, 24.0));
        app.world_mut().spawn((
            Layout {
                width: Size::Px(32.0),
                height: Size::Px(24.0),
                ..Layout::row()
            },
            Color::rgb(0.2, 0.45, 0.8),
        ));
        let frame = rndr_paint::frame(&mut app);
        let mut exporter = Exporter::new().expect("graphics adapter");
        let bytes = exporter
            .render_frame(Some(app.world()), &frame, 32, 24, 1.0)
            .expect("bytes");
        let first = exporter
            .render_frame_texture(Some(app.world()), &frame, 32, 24, 1.0, FrameFormat::Srgb8)
            .expect("texture");
        let second = exporter
            .render_frame_texture(Some(app.world()), &frame, 32, 24, 1.0, FrameFormat::Srgb8)
            .expect("reused texture");
        assert_eq!(first.texture, second.texture, "same size reallocates");
        assert_eq!((first.width, first.height), (32, 24));
        let sampled = exporter.read_frame_texture(&second).expect("read");
        assert_eq!(sampled, bytes);
        let wide = exporter
            .render_frame_texture(Some(app.world()), &frame, 40, 24, 1.0, FrameFormat::Srgb8)
            .expect("resized");
        assert_ne!(wide.texture, first.texture);
        let err = exporter
            .render_frame_texture(Some(app.world()), &frame, 9000, 16, 1.0, FrameFormat::Srgb8)
            .unwrap_err();
        assert!(matches!(
            err,
            ExportError::TooLarge {
                width: 9000,
                height: 16
            }
        ));
    }

    #[cfg(feature = "capture")]
    #[test]
    fn linear_target_round_trips_near_the_srgb_path() {
        use rndr_core::fx::Glow;
        use rndr_core::{
            set_parent, App, Blur, Color, Filter, Filters, Gradient, Label, Layout, Opacity, Size,
            Viewport,
        };
        let mut app = App::new();
        app.world_mut().insert_resource(Viewport::new(96.0, 72.0));
        let page = app.world_mut().spawn((
            Layout {
                width: Size::Px(96.0),
                height: Size::Px(72.0),
                ..Layout::column()
            },
            Color::rgb(0.93, 0.94, 0.95),
        ));
        let gradient = app.world_mut().spawn((
            Layout {
                width: Size::Px(96.0),
                height: Size::Px(20.0),
                ..Layout::row()
            },
            Gradient::vertical(Color::rgb(0.15, 0.35, 0.85), Color::rgb(0.95, 0.55, 0.15)),
        ));
        set_parent(app.world_mut(), gradient, page);
        let label = app.world_mut().spawn((
            Layout {
                width: Size::Px(80.0),
                height: Size::Px(18.0),
                ..Layout::row()
            },
            Label::new("Ag"),
            Color::rgb(0.1, 0.12, 0.16),
        ));
        set_parent(app.world_mut(), label, page);
        let faded = app.world_mut().spawn((
            Layout {
                width: Size::Px(36.0),
                height: Size::Px(24.0),
                ..Layout::row()
            },
            Opacity(0.45),
        ));
        set_parent(app.world_mut(), faded, page);
        let ink = app.world_mut().spawn((
            Layout {
                width: Size::Px(36.0),
                height: Size::Px(24.0),
                ..Layout::row()
            },
            Color::rgb(0.1, 0.65, 0.35),
            Filters::new([Filter::grayscale()]),
            Glow::new(Color::rgb(0.2, 0.85, 0.4))
                .radius(4.0)
                .intensity(0.4),
        ));
        set_parent(app.world_mut(), ink, faded);
        let soft = app.world_mut().spawn((
            Layout {
                width: Size::Px(28.0),
                height: Size::Px(18.0),
                ..Layout::row()
            },
            Color::rgb(0.05, 0.05, 0.08),
            Blur(3.0),
        ));
        set_parent(app.world_mut(), soft, page);
        let frame = rndr_paint::frame(&mut app);
        let mut exporter = Exporter::new().expect("graphics adapter");
        let srgb = exporter
            .render_frame(Some(app.world()), &frame, 96, 72, 1.0)
            .expect("srgb");
        let texture = exporter
            .render_frame_texture(
                Some(app.world()),
                &frame,
                96,
                72,
                1.0,
                FrameFormat::Linear16,
            )
            .expect("rgba16float");
        assert_eq!(texture.format, wgpu::TextureFormat::Rgba16Float);
        let again = exporter
            .render_frame_texture(
                Some(app.world()),
                &frame,
                96,
                72,
                1.0,
                FrameFormat::Linear16,
            )
            .expect("reused linear");
        assert_eq!(again.texture, texture.texture);
        let encoded = exporter.read_frame_texture(&again).expect("encode");
        let linear = exporter.read_linear(&again).expect("linear");
        assert_eq!(linear.rgba.len(), 96 * 72 * 4);
        assert!(linear.rgba.iter().any(|channel| *channel > 0.0));
        let mut worst = 0u8;
        for (a, b) in srgb.rgba.iter().zip(&encoded.rgba) {
            worst = worst.max(a.abs_diff(*b));
        }
        let worst = max_channel_delta(&srgb, &encoded).expect("same size");
        assert!(
            worst <= DEFAULT_CHANNEL_TOLERANCE,
            "linear encode differed from srgb by {worst}, tolerance {DEFAULT_CHANNEL_TOLERANCE}"
        );
    }
}
