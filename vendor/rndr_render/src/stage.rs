//! Project a captured frame onto a textured quad.
//!
//! This stays in `rndr_render` behind the `capture` feature. A quad samples a
//! [`crate::FrameTexture`] on the exporter's device and writes a
//! [`crate::stage::StageFrame`] of the same shape. A separate crate would only
//! forward those types across a publish boundary.
//!
//! Colour is premultiplied on the way in, in the blend, and in the target.
//! The UI pass already stores associated colour. This pass samples that
//! colour, blends with source factor one, and writes associated colour. It
//! does not un-premultiply or multiply by alpha again.
//!
//! The UI pass has no depth buffer. This pass has one, and only this pass
//! uses it for the depth test. The pass is multisampled.
//! [`crate::stage::Stage::DEFAULT_SAMPLES`] is 4 when `Rgba16Float` can store
//! and resolve that count, the same rule as the exporter, and 1 otherwise.
//! The resolve averages premultiplied samples into the single-sample target.
//! [`crate::stage::Stage::SUPERSAMPLE`] is the capture scale that renders the
//! interface at twice the stage's pixel size. The stage also builds a mip
//! chain and samples it with a linear mip filter.
//!
//! The hardware depth buffer stays multisampled, so a later pass cannot
//! sample it. The fragment shader writes linear view-space distance into a
//! second `Rgba16Float` target, `(distance, 1, 0, 0)` per covered sample, and
//! that target resolves with the colour. Covered samples average with the
//! clear `(0, 0, 0, 0)`, so distance is red divided by green, and a green of
//! zero is a miss. [`crate::post`] reads that target.
//!
//! [`crate::DEFAULT_CHANNEL_TOLERANCE`] is the usual limit when an sRGB
//! readback of this target is compared with another 8-bit image. The
//! comparison takes the limit as an argument.

use std::mem::size_of;
use std::num::NonZeroU64;

use glam::{Mat4, Vec3};

use crate::export::{self, aligned_row, check_size, decode_linear_image, map_buffer, ExportError};
use crate::scene::choose_samples;
use crate::Exporter;
use crate::FrameTexture;

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
pub(crate) const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Thin-lens parameters for [`Camera::circle_of_confusion`].
///
/// Distances are world units, the same units as the view. [`Lens::closed`] is
/// a stopped-down aperture: the circle of confusion is zero until a caller
/// sets a real lens. [`crate::post`] does not read the projection matrix, so
/// `fov_y` has to be the vertical field the picture was framed with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lens {
    /// Focus distance along the camera's forward axis. The circle of
    /// confusion is zero here.
    pub focus: f32,
    /// f-number. The aperture diameter is `focal_length / aperture`.
    pub aperture: f32,
    /// Focal length in world units.
    pub focal_length: f32,
    /// Vertical field of view in radians. This maps the sensor to pixels.
    pub fov_y: f32,
}

impl Lens {
    /// f/1,000,000 at a 0.05 focal length. The circle of confusion is zero
    /// for any finite depth.
    pub const fn closed() -> Self {
        Self {
            focus: 1.0,
            aperture: 1.0e6,
            focal_length: 0.05,
            fov_y: 1.0,
        }
    }
}

/// Right-handed camera. [`Self::view_projection`] is wgpu clip space: x and y
/// in −1..1, y up, z in 0..1.
///
/// [`Self::new`] starts from [`Lens::closed`]. [`Self::with_lens`] is what
/// gives a depth-of-field pass a circle of confusion.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    projection: Mat4,
    view: Mat4,
    lens: Lens,
}

impl Camera {
    /// `projection` from [`Self::perspective`] or [`Self::orthographic`], and
    /// `view` from [`Self::look_at`]. The lens is [`Lens::closed`].
    pub fn new(projection: Mat4, view: Mat4) -> Self {
        Self {
            projection,
            view,
            lens: Lens::closed(),
        }
    }

    /// Replace the lens. The projection and the view stay.
    pub fn with_lens(mut self, lens: Lens) -> Self {
        self.lens = lens;
        self
    }

    /// Lens used by [`Self::circle_of_confusion`].
    pub fn lens(self) -> Lens {
        self.lens
    }

    /// View-space distance of `world` along the camera's forward axis.
    ///
    /// [`Self::look_at`] looks down −Z, so this is `-eye.z`. A point on the
    /// camera plane is zero. The stage writes this value into the sampleable
    /// depth target.
    pub fn linear_depth(self, world: Vec3) -> f32 {
        let eye = self.view * world.extend(1.0);
        -eye.z
    }

    /// Circle of confusion in pixels for an image `image_height` tall.
    ///
    /// `diameter * |focal_length * (focus - depth)| / |depth * (focus - focal_length)|`
    /// is the size on the sensor. The sensor height is
    /// `2 * focal_length * tan(fov_y / 2)`, and that length fills
    /// `image_height` pixels. The result is zero at the focus distance, for a
    /// non-positive depth, and for [`Lens::closed`]. Non-finite inputs are
    /// zero. The depth-of-field gather clamps this to the longer side of the
    /// frame.
    pub fn circle_of_confusion(self, depth: f32, image_height: f32) -> f32 {
        let scale = self.coc_scale(image_height);
        if scale <= 0.0 || !depth.is_finite() || depth <= 0.0 {
            return 0.0;
        }
        let focus = self.lens.focus;
        let focal = self.lens.focal_length;
        let denom = (depth * (focus - focal)).abs();
        if denom < 1.0e-6 {
            return 0.0;
        }
        let pixels = scale * (focus - depth).abs() / denom;
        if pixels.is_finite() {
            pixels
        } else {
            0.0
        }
    }

    pub(crate) fn coc_scale(self, image_height: f32) -> f32 {
        let lens = self.lens;
        if !lens.aperture.is_finite()
            || !lens.focal_length.is_finite()
            || !lens.fov_y.is_finite()
            || !image_height.is_finite()
            || lens.aperture <= 0.0
            || lens.focal_length <= 0.0
            || lens.fov_y <= 0.0
            || image_height <= 0.0
        {
            return 0.0;
        }
        let diameter = lens.focal_length / lens.aperture;
        let sensor_height = 2.0 * lens.focal_length * (lens.fov_y * 0.5).tan();
        if !diameter.is_finite() || !sensor_height.is_finite() || sensor_height < 1.0e-8 {
            return 0.0;
        }
        let scale = diameter * lens.focal_length / sensor_height * image_height;
        if scale.is_finite() {
            scale
        } else {
            0.0
        }
    }

    /// Right-handed perspective. `fov_y` is the vertical field of view in
    /// radians. `near` and `far` are positive distances with `near < far`.
    ///
    /// glam's [`Mat4::perspective_rh`] already writes wgpu's depth range, 0 at
    /// the near plane and 1 at the far plane.
    pub fn perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
        Mat4::perspective_rh(fov_y, aspect, near, far)
    }

    /// Right-handed orthographic window. `left < right`, `bottom < top`.
    /// `near` and `far` are positive distances with `near < far`.
    ///
    /// glam's [`Mat4::orthographic_rh`] already writes wgpu's depth range.
    pub fn orthographic(left: f32, right: f32, bottom: f32, top: f32, near: f32, far: f32) -> Mat4 {
        Mat4::orthographic_rh(left, right, bottom, top, near, far)
    }

    /// Camera at `eye`, looking toward `target`. `up` is the world's up axis.
    pub fn look_at(eye: Vec3, target: Vec3, up: Vec3) -> Mat4 {
        Mat4::look_at_rh(eye, target, up)
    }

    /// `projection * view`.
    pub fn view_projection(self) -> Mat4 {
        self.projection * self.view
    }
}

/// One textured quad. The mesh is the unit square in the XY plane, x and y
/// from −0.5 to 0.5, z = 0, facing +Z. UV (0, 0) is the top-left texel, the
/// same corner as the first row of a capture. [`Self::model`] places it.
///
/// The texture is sampled as stored. A [`crate::FrameFormat::Linear16`] frame
/// is already premultiplied linear colour. This type does not rescale alpha.
#[derive(Clone, Debug)]
pub struct ProjectedQuad {
    /// Column-major model matrix, applied before the camera.
    pub model: Mat4,
    /// Sampleable texture. Mip 0 is copied; the stage builds the rest.
    pub texture: wgpu::Texture,
    /// View of mip 0.
    pub base: wgpu::TextureView,
}

impl ProjectedQuad {
    /// Quad textured by `frame`. The frame must be
    /// [`wgpu::TextureFormat::Rgba16Float`].
    pub fn from_frame(model: Mat4, frame: &FrameTexture) -> Self {
        Self {
            model,
            texture: frame.texture.clone(),
            base: frame.view.clone(),
        }
    }

    /// A `width` by `height` quad in the XY plane, centered on the origin.
    pub fn facing(width: f32, height: f32, frame: &FrameTexture) -> Self {
        Self::from_frame(Mat4::from_scale(Vec3::new(width, height, 1.0)), frame)
    }
}

/// Linear colour of one stage draw. Same shape as a [`FrameTexture`]: sample
/// it, or read it back to 8-bit sRGB.
///
/// Texels are premultiplied [`wgpu::TextureFormat::Rgba16Float`].
///
/// The matching sampleable depth is [`Stage::linear_depth`], not a field of
/// this frame. The hardware depth buffer is multisampled and is not it.
#[derive(Clone, Debug)]
pub struct StageFrame {
    /// Colour target.
    pub texture: wgpu::Texture,
    /// Default view of [`Self::texture`].
    pub view: wgpu::TextureView,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Always [`wgpu::TextureFormat::Rgba16Float`].
    pub format: wgpu::TextureFormat,
}

/// Resolved linear depth from the last [`Stage::project`].
///
/// Texels are [`wgpu::TextureFormat::Rgba16Float`]. Red is the view-space
/// distance times coverage, green is coverage, and blue and alpha are zero.
/// Distance is red divided by green. A green of zero is a sample the geometry
/// missed; the hardware clear is `(0, 0, 0, 0)`, so the resolve does not pull
/// a silhouette toward a far depth. This is a colour target because a
/// multisampled depth texture cannot be sampled, and wgpu has no depth
/// resolve. The format is the colour format, so it resolves exactly when the
/// colour target does.
#[derive(Clone, Debug)]
pub struct StageDepth {
    /// Single-sample depth target.
    pub texture: wgpu::Texture,
    /// Default view of [`Self::texture`].
    pub view: wgpu::TextureView,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Always [`wgpu::TextureFormat::Rgba16Float`].
    pub format: wgpu::TextureFormat,
}

/// Offscreen projector. The resolved colour target, the multisampled colour
/// and depth attachments, and each mip chain are kept while their size and
/// sample count stay the same.
pub struct Stage {
    width: u32,
    height: u32,
    requested_samples: u32,
    gpu: Option<StageGpu>,
}

struct StageGpu {
    samples: u32,
    pipeline: wgpu::RenderPipeline,
    downsample: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    blit_sampler: wgpu::Sampler,
    uniform_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    uniform: wgpu::Buffer,
    uniform_stride: u64,
    vertices: wgpu::Buffer,
    color: Option<ColorTarget>,
    mips: Vec<MipChain>,
}

struct ColorTarget {
    size: [u32; 2],
    samples: u32,
    /// Single-sample resolve target. This is the [`StageFrame`] texture.
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// Multisampled colour. `None` at one sample. Kept so the attachment
    /// outlives its view.
    _msaa: Option<wgpu::Texture>,
    msaa_view: Option<wgpu::TextureView>,
    /// Kept so the depth image outlives the view that samples it.
    _depth: wgpu::Texture,
    depth_view: wgpu::TextureView,
    /// Multisampled linear-depth colour. `None` at one sample.
    _depth_color_msaa: Option<wgpu::Texture>,
    depth_color_msaa_view: Option<wgpu::TextureView>,
    /// Resolved linear depth. This is the [`StageDepth`] texture.
    depth_color: wgpu::Texture,
    depth_color_view: wgpu::TextureView,
    read: wgpu::Buffer,
    stride: u32,
    depth_read: wgpu::Buffer,
    depth_stride: u32,
}

struct MipChain {
    source: wgpu::Texture,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    levels: Vec<MipLevel>,
}

struct MipLevel {
    width: u32,
    height: u32,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl Stage {
    /// Capture scale that renders the interface at twice the stage's pixel
    /// size. Pass it as `scale` to [`crate::sequence::FrameSequence::new`],
    /// and pass [`Self::supersampled`] width and height as the capture size.
    /// Logical points then match this stage, while the texture is 2×.
    pub const SUPERSAMPLE: f32 = 2.0;

    /// Sample count requested by [`Self::new`]. The first [`Self::project`]
    /// keeps this count when `Rgba16Float` can store and resolve it and the
    /// depth format can store it, and uses 1 otherwise. That is the same
    /// resolve test the exporter uses for a frame target.
    pub const DEFAULT_SAMPLES: u32 = 4;

    /// Stage image of `width` by `height` pixels at [`Self::DEFAULT_SAMPLES`].
    /// Fails when the size is empty or above the export cap.
    pub fn new(width: u32, height: u32) -> Result<Self, ExportError> {
        check_size(width, height)?;
        Ok(Self {
            width,
            height,
            requested_samples: Self::DEFAULT_SAMPLES,
            gpu: None,
        })
    }

    /// Request `samples` per pixel. `1` draws the silhouette without
    /// multisampling. A count the adapter cannot store and resolve for
    /// `Rgba16Float` becomes 1 on the next [`Self::project`].
    ///
    /// [`Self::samples`] is the count actually used, known after that draw.
    pub fn with_samples(mut self, samples: u32) -> Self {
        self.requested_samples = samples.max(1);
        self
    }

    /// Samples used by the last draw, or `None` before the first
    /// [`Self::project`]. The adapter chooses then: the requested count, or 1
    /// when `Rgba16Float` cannot resolve it.
    pub fn samples(&self) -> Option<u32> {
        self.gpu.as_ref().map(|gpu| gpu.samples)
    }

    /// Pixel size of the stage.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Pixel size of a capture at [`Self::SUPERSAMPLE`], and that scale.
    ///
    /// Logical points stay `self`'s width and height. The returned width and
    /// height are the capture's physical pixels.
    pub fn supersampled(&self) -> (u32, u32, f32) {
        let scale = Self::SUPERSAMPLE;
        let width = (self.width as f32 * scale).round() as u32;
        let height = (self.height as f32 * scale).round() as u32;
        (width, height, scale)
    }

    /// Draw `quads` with `camera`.
    ///
    /// The depth test is less-than and depth is written, so a nearer opaque
    /// quad hides a farther one whichever is submitted first. Where two quads
    /// are both translucent, premultiplied blending follows submission order:
    /// submit those far to near. A fragment behind a surface that already
    /// wrote depth is rejected, including a translucent surface drawn earlier.
    ///
    /// Only [`wgpu::TextureFormat::Rgba16Float`] sources are accepted. The
    /// colour target is cleared to transparent black, which is the
    /// premultiplied empty colour. Geometry is drawn into a multisampled
    /// colour buffer, a multisampled linear-depth colour buffer, and a
    /// multisampled hardware depth buffer. Colour and linear depth resolve
    /// by averaging the samples, which keeps the stored colour premultiplied
    /// and keeps a partial pixel's distance equal to the covered samples.
    /// [`Self::samples`] reports the count. [`Self::linear_depth`] is the
    /// resolved distance after this returns.
    pub fn project(
        &mut self,
        exporter: &Exporter,
        camera: &Camera,
        quads: &[ProjectedQuad],
    ) -> Result<StageFrame, ExportError> {
        let _guard = export::headless_gpu_lock();
        for quad in quads {
            if quad.texture.format() != COLOR_FORMAT {
                return Err(ExportError::Format);
            }
        }
        self.ensure_gpu(exporter)?;
        self.ensure_color(exporter)?;
        self.ensure_uniform(exporter, quads.len())?;
        self.ensure_chains(exporter, quads)?;
        let stride = self.gpu.as_ref().expect("stage gpu").uniform_stride;
        for (index, quad) in quads.iter().enumerate() {
            let mvp = camera.view_projection() * quad.model;
            let model_view = camera.view * quad.model;
            let gpu = self.gpu.as_ref().expect("stage gpu");
            exporter.queue().write_buffer(
                &gpu.uniform,
                stride * index as u64,
                &uniform_bytes(&mvp, &model_view),
            );
        }
        let mut encoder =
            exporter
                .device()
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("stage"),
                });
        self.record_mips(exporter, &mut encoder, quads)?;
        self.record_quads(exporter, &mut encoder, quads, stride)?;
        exporter.queue().submit(Some(encoder.finish()));
        let color = self
            .gpu
            .as_ref()
            .expect("stage gpu")
            .color
            .as_ref()
            .expect("stage color");
        Ok(StageFrame {
            texture: color.texture.clone(),
            view: color.view.clone(),
            width: self.width,
            height: self.height,
            format: COLOR_FORMAT,
        })
    }

    /// Encode `frame` to 8-bit sRGB.
    ///
    /// Linear colour goes through the sRGB transfer. Alpha is coverage times
    /// 255. The source is premultiplied, and so is the encoded image. `frame`
    /// must be the target last drawn by this stage.
    pub fn read(
        &self,
        exporter: &Exporter,
        frame: &StageFrame,
    ) -> Result<crate::RgbaImage, ExportError> {
        let _guard = export::headless_gpu_lock();
        let gpu = self.gpu.as_ref().ok_or(ExportError::Device)?;
        let color = gpu
            .color
            .as_ref()
            .filter(|color| color.texture == frame.texture)
            .ok_or(ExportError::Device)?;
        let mut encoder =
            exporter
                .device()
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("stage-read"),
                });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &color.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &color.read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(color.stride),
                    rows_per_image: Some(frame.height),
                },
            },
            wgpu::Extent3d {
                width: frame.width,
                height: frame.height,
                depth_or_array_layers: 1,
            },
        );
        exporter.queue().submit(Some(encoder.finish()));
        let bytes = map_buffer(exporter.device(), &color.read)?;
        Ok(decode_linear_image(frame.width, frame.height, color.stride, &bytes).0)
    }

    /// Packed linear depth of the last [`Self::project`], as [`crate::LinearImage`].
    ///
    /// Red is distance times coverage and green is coverage. `frame` must be
    /// the colour target that draw returned.
    pub fn read_depth(
        &self,
        exporter: &Exporter,
        frame: &StageFrame,
    ) -> Result<crate::LinearImage, ExportError> {
        let _guard = export::headless_gpu_lock();
        let gpu = self.gpu.as_ref().ok_or(ExportError::Device)?;
        let color = gpu
            .color
            .as_ref()
            .filter(|color| color.texture == frame.texture)
            .ok_or(ExportError::Device)?;
        let mut encoder =
            exporter
                .device()
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("stage-depth-read"),
                });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &color.depth_color,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &color.depth_read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(color.depth_stride),
                    rows_per_image: Some(frame.height),
                },
            },
            wgpu::Extent3d {
                width: frame.width,
                height: frame.height,
                depth_or_array_layers: 1,
            },
        );
        exporter.queue().submit(Some(encoder.finish()));
        let bytes = map_buffer(exporter.device(), &color.depth_read)?;
        Ok(decode_linear_image(frame.width, frame.height, color.depth_stride, &bytes).1)
    }

    /// Sampleable linear depth from the last [`Self::project`].
    ///
    /// `None` before the first draw. See [`StageDepth`] for the packing and
    /// for why this is not the hardware depth buffer.
    pub fn linear_depth(&self) -> Option<StageDepth> {
        let color = self.gpu.as_ref()?.color.as_ref()?;
        Some(StageDepth {
            texture: color.depth_color.clone(),
            view: color.depth_color_view.clone(),
            width: color.size[0],
            height: color.size[1],
            format: COLOR_FORMAT,
        })
    }

    fn ensure_gpu(&mut self, exporter: &Exporter) -> Result<(), ExportError> {
        let samples = resolve_samples(exporter, self.requested_samples);
        if self.gpu.as_ref().is_some_and(|gpu| gpu.samples == samples) {
            return Ok(());
        }
        let device = exporter.device();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stage-quad"),
            source: wgpu::ShaderSource::Wgsl(QUAD_SHADER.into()),
        });
        let down = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stage-mip"),
            source: wgpu::ShaderSource::Wgsl(MIP_SHADER.into()),
        });
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stage-mvp"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(128),
                },
                count: None,
            }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stage-tex"),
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
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stage"),
            bind_group_layouts: &[Some(&uniform_layout), Some(&texture_layout)],
            immediate_size: 0,
        });
        let down_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stage-mip"),
            bind_group_layouts: &[Some(&texture_layout)],
            immediate_size: 0,
        });
        let pipeline =
            device.create_render_pipeline(&quad_pipeline(&pipeline_layout, &shader, samples));
        let downsample = device.create_render_pipeline(&mip_pipeline(&down_layout, &down));
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("stage"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let blit_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("stage-mip"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let align = u64::from(device.limits().min_uniform_buffer_offset_alignment).max(64);
        let uniform_stride = 128u64.div_ceil(align) * align;
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage-mvp"),
            size: uniform_stride * 4,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage-quad"),
            size: QUAD.len() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        exporter.queue().write_buffer(&vertices, 0, &QUAD);
        self.gpu = Some(StageGpu {
            samples,
            pipeline,
            downsample,
            sampler,
            blit_sampler,
            uniform_layout,
            texture_layout,
            uniform,
            uniform_stride,
            vertices,
            color: None,
            mips: Vec::new(),
        });
        Ok(())
    }

    fn ensure_color(&mut self, exporter: &Exporter) -> Result<(), ExportError> {
        let gpu = self.gpu.as_mut().expect("stage gpu");
        let samples = gpu.samples;
        if gpu.color.as_ref().is_some_and(|color| {
            color.size == [self.width, self.height] && color.samples == samples
        }) {
            return Ok(());
        }
        let device = exporter.device();
        let texture = device.create_texture(&color_desc(self.width, self.height));
        let view = texture.create_view(&Default::default());
        let (msaa, msaa_view) = if samples > 1 {
            let msaa = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("stage-msaa"),
                size: extent(self.width, self.height),
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format: COLOR_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let msaa_view = msaa.create_view(&Default::default());
            (Some(msaa), Some(msaa_view))
        } else {
            (None, None)
        };
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("stage-depth"),
            size: extent(self.width, self.height),
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth.create_view(&Default::default());
        let depth_color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("stage-linear-depth"),
            ..color_desc(self.width, self.height)
        });
        let depth_color_view = depth_color.create_view(&Default::default());
        let (depth_color_msaa, depth_color_msaa_view) = if samples > 1 {
            let msaa = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("stage-linear-depth-msaa"),
                size: extent(self.width, self.height),
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format: COLOR_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let view = msaa.create_view(&Default::default());
            (Some(msaa), Some(view))
        } else {
            (None, None)
        };
        let stride = aligned_row(self.width.saturating_mul(8));
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage-read"),
            size: u64::from(stride) * u64::from(self.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let depth_stride = stride;
        let depth_read = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage-depth-read"),
            size: u64::from(depth_stride) * u64::from(self.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        gpu.color = Some(ColorTarget {
            size: [self.width, self.height],
            samples,
            texture,
            view,
            _msaa: msaa,
            msaa_view,
            _depth: depth,
            depth_view,
            _depth_color_msaa: depth_color_msaa,
            depth_color_msaa_view,
            depth_color,
            depth_color_view,
            read,
            stride,
            depth_read,
            depth_stride,
        });
        Ok(())
    }

    fn ensure_uniform(&mut self, exporter: &Exporter, count: usize) -> Result<(), ExportError> {
        let gpu = self.gpu.as_ref().expect("stage gpu");
        let bytes = gpu.uniform_stride * count.max(1) as u64;
        if gpu.uniform.size() >= bytes {
            return Ok(());
        }
        let uniform = exporter.device().create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage-mvp"),
            size: bytes,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.gpu.as_mut().expect("stage gpu").uniform = uniform;
        Ok(())
    }

    fn ensure_chains(
        &mut self,
        exporter: &Exporter,
        quads: &[ProjectedQuad],
    ) -> Result<(), ExportError> {
        let gpu = self.gpu.as_mut().expect("stage gpu");
        gpu.mips
            .retain(|chain| quads.iter().any(|quad| quad.texture == chain.source));
        for quad in quads {
            if gpu.mips.iter().any(|chain| chain.source == quad.texture) {
                continue;
            }
            gpu.mips.push(MipChain::allocate(exporter, quad)?);
        }
        Ok(())
    }

    fn record_mips(
        &self,
        exporter: &Exporter,
        encoder: &mut wgpu::CommandEncoder,
        quads: &[ProjectedQuad],
    ) -> Result<(), ExportError> {
        let gpu = self.gpu.as_ref().expect("stage gpu");
        let mut seen: Vec<wgpu::Texture> = Vec::new();
        for quad in quads {
            if seen.iter().any(|texture| texture == &quad.texture) {
                continue;
            }
            seen.push(quad.texture.clone());
            let chain = gpu
                .mips
                .iter()
                .find(|chain| chain.source == quad.texture)
                .expect("mip chain");
            record_chain(
                encoder,
                exporter.device(),
                &gpu.downsample,
                &gpu.blit_sampler,
                &gpu.texture_layout,
                quad,
                chain,
            );
        }
        Ok(())
    }

    fn record_quads(
        &self,
        exporter: &Exporter,
        encoder: &mut wgpu::CommandEncoder,
        quads: &[ProjectedQuad],
        stride: u64,
    ) -> Result<(), ExportError> {
        let gpu = self.gpu.as_ref().expect("stage gpu");
        let color = gpu.color.as_ref().expect("stage color");
        let device = exporter.device();
        let mut texture_binds = Vec::with_capacity(quads.len());
        let mut matrix_binds = Vec::with_capacity(quads.len());
        for (index, quad) in quads.iter().enumerate() {
            let chain = gpu
                .mips
                .iter()
                .find(|chain| chain.source == quad.texture)
                .expect("mip chain");
            texture_binds.push(texture_bind(
                device,
                &gpu.texture_layout,
                &chain.view,
                &gpu.sampler,
            ));
            matrix_binds.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("stage-mvp"),
                layout: &gpu.uniform_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &gpu.uniform,
                        offset: stride * index as u64,
                        size: NonZeroU64::new(128),
                    }),
                }],
            }));
        }
        let msaa = color.msaa_view.as_ref();
        let resolved = &color.view;
        let attachment = msaa.unwrap_or(resolved);
        let resolve = msaa.map(|_| resolved);
        let depth_msaa = color.depth_color_msaa_view.as_ref();
        let depth_resolved = &color.depth_color_view;
        let depth_attachment = depth_msaa.unwrap_or(depth_resolved);
        let depth_resolve = depth_msaa.map(|_| depth_resolved);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("stage-quads"),
            color_attachments: &[
                Some(wgpu::RenderPassColorAttachment {
                    view: attachment,
                    depth_slice: None,
                    resolve_target: resolve,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: depth_attachment,
                    depth_slice: None,
                    resolve_target: depth_resolve,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                }),
            ],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &color.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&gpu.pipeline);
        pass.set_vertex_buffer(0, gpu.vertices.slice(..));
        for index in 0..quads.len() {
            pass.set_bind_group(0, &matrix_binds[index], &[]);
            pass.set_bind_group(1, &texture_binds[index], &[]);
            pass.draw(0..6, 0..1);
        }
        Ok(())
    }
}

impl MipChain {
    fn allocate(exporter: &Exporter, quad: &ProjectedQuad) -> Result<Self, ExportError> {
        let width = quad.texture.width();
        let height = quad.texture.height();
        check_size(width, height)?;
        let count = mip_count(width, height);
        let texture = exporter.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("stage-mips"),
            size: extent(width, height),
            mip_level_count: count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let mut levels = Vec::new();
        let mut level_w = width;
        let mut level_h = height;
        for _ in 1..count {
            level_w = (level_w / 2).max(1);
            level_h = (level_h / 2).max(1);
            let texture = exporter.device().create_texture(&wgpu::TextureDescriptor {
                label: Some("stage-mip-level"),
                size: extent(level_w, level_h),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: COLOR_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            levels.push(MipLevel {
                width: level_w,
                height: level_h,
                texture,
                view,
            });
        }
        Ok(Self {
            source: quad.texture.clone(),
            texture,
            view,
            levels,
        })
    }
}

fn record_chain(
    encoder: &mut wgpu::CommandEncoder,
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    sampler: &wgpu::Sampler,
    layout: &wgpu::BindGroupLayout,
    quad: &ProjectedQuad,
    chain: &MipChain,
) {
    copy_level(
        encoder,
        &quad.texture,
        0,
        &chain.texture,
        0,
        quad.texture.width(),
        quad.texture.height(),
    );
    if chain.levels.is_empty() {
        return;
    }
    blit_level(
        encoder,
        device,
        pipeline,
        sampler,
        layout,
        &quad.base,
        &chain.levels[0],
    );
    copy_level(
        encoder,
        &chain.levels[0].texture,
        0,
        &chain.texture,
        1,
        chain.levels[0].width,
        chain.levels[0].height,
    );
    for index in 1..chain.levels.len() {
        blit_level(
            encoder,
            device,
            pipeline,
            sampler,
            layout,
            &chain.levels[index - 1].view,
            &chain.levels[index],
        );
        copy_level(
            encoder,
            &chain.levels[index].texture,
            0,
            &chain.texture,
            (index + 1) as u32,
            chain.levels[index].width,
            chain.levels[index].height,
        );
    }
}

fn blit_level(
    encoder: &mut wgpu::CommandEncoder,
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    sampler: &wgpu::Sampler,
    layout: &wgpu::BindGroupLayout,
    source: &wgpu::TextureView,
    dest: &MipLevel,
) {
    let bind = texture_bind(device, layout, source, sampler);
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("stage-mip"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &dest.view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, &bind, &[]);
    pass.draw(0..3, 0..1);
}

fn copy_level(
    encoder: &mut wgpu::CommandEncoder,
    source: &wgpu::Texture,
    source_mip: u32,
    dest: &wgpu::Texture,
    dest_mip: u32,
    width: u32,
    height: u32,
) {
    encoder.copy_texture_to_texture(
        wgpu::TexelCopyTextureInfo {
            texture: source,
            mip_level: source_mip,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyTextureInfo {
            texture: dest,
            mip_level: dest_mip,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        extent(width, height),
    );
}

fn resolve_samples(exporter: &Exporter, requested: u32) -> u32 {
    let requested = requested.max(1);
    if requested == 1 {
        return 1;
    }
    let adapter = exporter.adapter();
    // `choose_samples` is the exporter's 4× test. Other counts use the same
    // flags: the format must store that many samples and resolve them.
    let color_ok = if requested == 4 {
        choose_samples(adapter, COLOR_FORMAT) == 4
    } else {
        let flags = adapter.get_texture_format_features(COLOR_FORMAT).flags;
        flags.sample_count_supported(requested)
            && flags.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE)
    };
    let depth_ok = adapter
        .get_texture_format_features(DEPTH_FORMAT)
        .flags
        .sample_count_supported(requested);
    if color_ok && depth_ok {
        requested
    } else {
        1
    }
}

fn quad_pipeline<'a>(
    layout: &'a wgpu::PipelineLayout,
    shader: &'a wgpu::ShaderModule,
    samples: u32,
) -> wgpu::RenderPipelineDescriptor<'a> {
    wgpu::RenderPipelineDescriptor {
        label: Some("stage-quad"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: (size_of::<f32>() * 5) as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x3,
                        offset: 0,
                        shader_location: 0,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x2,
                        offset: (size_of::<f32>() * 3) as u64,
                        shader_location: 1,
                    },
                ],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[
                Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                }),
                Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                }),
            ],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            front_face: wgpu::FrontFace::Ccw,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    }
}

fn mip_pipeline<'a>(
    layout: &'a wgpu::PipelineLayout,
    shader: &'a wgpu::ShaderModule,
) -> wgpu::RenderPipelineDescriptor<'a> {
    wgpu::RenderPipelineDescriptor {
        label: Some("stage-mip"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: COLOR_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    }
}

fn color_desc(width: u32, height: u32) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: Some("stage-color"),
        size: extent(width, height),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    }
}

fn extent(width: u32, height: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

fn texture_bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("stage-tex"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn uniform_bytes(mvp: &Mat4, model_view: &Mat4) -> [u8; 128] {
    let mut out = [0u8; 128];
    write_matrix(&mut out[..64], mvp);
    write_matrix(&mut out[64..], model_view);
    out
}

fn write_matrix(out: &mut [u8], matrix: &Mat4) {
    for (index, value) in matrix.to_cols_array().into_iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
}

fn mip_count(width: u32, height: u32) -> u32 {
    let side = width.max(height).max(1);
    u32::BITS - side.leading_zeros()
}

/// XY quad, z = 0, facing +Z. UV (0, 0) is the top-left.
const QUAD: [u8; 120] = {
    const fn corner(x: f32, y: f32, u: f32, v: f32) -> [f32; 5] {
        [x, y, 0.0, u, v]
    }
    let corners = [
        corner(-0.5, 0.5, 0.0, 0.0),
        corner(0.5, 0.5, 1.0, 0.0),
        corner(0.5, -0.5, 1.0, 1.0),
        corner(-0.5, 0.5, 0.0, 0.0),
        corner(0.5, -0.5, 1.0, 1.0),
        corner(-0.5, -0.5, 0.0, 1.0),
    ];
    let mut out = [0u8; 120];
    let mut index = 0;
    while index < 6 {
        let mut channel = 0;
        while channel < 5 {
            let bytes = corners[index][channel].to_le_bytes();
            let at = (index * 5 + channel) * 4;
            out[at] = bytes[0];
            out[at + 1] = bytes[1];
            out[at + 2] = bytes[2];
            out[at + 3] = bytes[3];
            channel += 1;
        }
        index += 1;
    }
    out
};

const QUAD_SHADER: &str = r#"
struct QuadUniform {
    mvp: mat4x4<f32>,
    model_view: mat4x4<f32>,
}
@group(0) @binding(0) var<uniform> quad: QuadUniform;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct Vin {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
}
struct Vout {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) eye_z: f32,
}
struct Fout {
    @location(0) color: vec4<f32>,
    @location(1) linear_depth: vec4<f32>,
}

@vertex
fn vs(input: Vin) -> Vout {
    var output: Vout;
    let world = vec4<f32>(input.pos, 1.0);
    output.clip = quad.mvp * world;
    // Right-handed view looks down −Z. The post chain divides red by green.
    let eye = quad.model_view * world;
    output.eye_z = max(-eye.z, 0.0);
    output.uv = input.uv;
    return output;
}

@fragment
fn fs(input: Vout) -> Fout {
    var output: Fout;
    // Premultiplied texel. The rasterizer interpolates `uv` with perspective.
    output.color = textureSample(tex, samp, input.uv);
    // Coverage is 1 on a rasterized sample. The resolve averages this with
    // the clear, so a partial pixel keeps the covered samples' distance.
    output.linear_depth = vec4<f32>(input.eye_z, 1.0, 0.0, 0.0);
    return output;
}
"#;

const MIP_SHADER: &str = r#"
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

struct Vout {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs(@builtin(vertex_index) index: u32) -> Vout {
    // One triangle covering clip space. UV (0, 0) is the top-left.
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, 1.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, -3.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(2.0, 0.0),
        vec2<f32>(0.0, 2.0),
    );
    var output: Vout;
    output.clip = vec4<f32>(positions[index], 0.0, 1.0);
    output.uv = uvs[index];
    return output;
}

@fragment
fn fs(input: Vout) -> @location(0) vec4<f32> {
    return textureSample(tex, samp, input.uv);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{max_channel_delta, RgbaImage, DEFAULT_CHANNEL_TOLERANCE};
    use glam::Vec4;

    fn exporter() -> Exporter {
        Exporter::new().expect("graphics adapter")
    }

    fn f16(value: f32) -> [u8; 2] {
        let bits: u16 = if value == 0.0 {
            0
        } else if value == 1.0 {
            0x3c00
        } else if (value - 0.5).abs() < 1.0e-6 {
            0x3800
        } else {
            panic!("test only encodes 0, 0.5, 1")
        };
        bits.to_le_bytes()
    }

    fn upload(exporter: &Exporter, width: u32, height: u32, pixels: &[[f32; 4]]) -> FrameTexture {
        let _guard = export::headless_gpu_lock();
        assert_eq!(pixels.len(), (width * height) as usize);
        let mut bytes = Vec::with_capacity(pixels.len() * 8);
        for pixel in pixels {
            for channel in pixel {
                bytes.extend(f16(*channel));
            }
        }
        let texture = exporter.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("stage-test"),
            size: extent(width, height),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let stride = aligned_row(width * 8);
        let mut padded = vec![0u8; stride as usize * height as usize];
        for y in 0..height as usize {
            let row = width as usize * 8;
            padded[y * stride as usize..y * stride as usize + row]
                .copy_from_slice(&bytes[y * row..(y + 1) * row]);
        }
        exporter.queue().write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &padded,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(height),
            },
            extent(width, height),
        );
        let view = texture.create_view(&Default::default());
        FrameTexture {
            texture,
            view,
            width,
            height,
            format: COLOR_FORMAT,
        }
    }

    fn quadrants(exporter: &Exporter) -> FrameTexture {
        let mut pixels = vec![[0.0; 4]; 32 * 32];
        for y in 0..32 {
            for x in 0..32 {
                pixels[(y * 32 + x) as usize] = match (x < 16, y < 16) {
                    (true, true) => [1.0, 0.0, 0.0, 1.0],
                    (false, true) => [0.0, 1.0, 0.0, 1.0],
                    (true, false) => [0.0, 0.0, 1.0, 1.0],
                    (false, false) => [1.0, 1.0, 0.0, 1.0],
                };
            }
        }
        upload(exporter, 32, 32, &pixels)
    }

    fn solid(exporter: &Exporter, color: [f32; 4]) -> FrameTexture {
        upload(exporter, 4, 4, &[color; 16])
    }

    fn pixel(image: &RgbaImage, x: u32, y: u32) -> [u8; 4] {
        let index = ((y * image.width + x) * 4) as usize;
        [
            image.rgba[index],
            image.rgba[index + 1],
            image.rgba[index + 2],
            image.rgba[index + 3],
        ]
    }

    fn within(image: &RgbaImage, x: u32, y: u32, expected: [u8; 4]) {
        let sample = pixel(image, x, y);
        for channel in 0..4 {
            let delta = sample[channel].abs_diff(expected[channel]);
            assert!(
                delta <= DEFAULT_CHANNEL_TOLERANCE,
                "pixel {x},{y} {sample:?} expected {expected:?} (tolerance {DEFAULT_CHANNEL_TOLERANCE})"
            );
        }
    }

    fn srgb8(linear: f32) -> u8 {
        let encoded = if linear <= 0.0031308 {
            12.92 * linear
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        };
        (encoded * 255.0).round().clamp(0.0, 255.0) as u8
    }

    fn facing_camera() -> Camera {
        Camera::new(
            Camera::orthographic(-1.0, 1.0, -1.0, 1.0, 0.1, 10.0),
            Camera::look_at(Vec3::new(0.0, 0.0, 2.0), Vec3::ZERO, Vec3::Y),
        )
    }

    #[test]
    fn a_point_in_front_of_the_camera_lands_in_clip() {
        let camera = Camera::new(
            Camera::perspective(std::f32::consts::FRAC_PI_2, 1.0, 0.1, 10.0),
            Camera::look_at(Vec3::new(0.0, 0.0, 2.0), Vec3::ZERO, Vec3::Y),
        );
        let clip = camera.view_projection() * Vec4::new(0.0, 0.0, 0.0, 1.0);
        let ndc = clip.truncate() / clip.w;
        assert!(ndc.x.abs() < 1.0e-4 && ndc.y.abs() < 1.0e-4, "{ndc:?}");
        assert!(ndc.z > 0.0 && ndc.z < 1.0, "{ndc:?}");

        let ortho = facing_camera();
        let clip = ortho.view_projection() * Vec4::new(0.5, 0.25, 0.0, 1.0);
        let ndc = clip.truncate() / clip.w;
        assert!((ndc.x - 0.5).abs() < 1.0e-4, "{ndc:?}");
        assert!((ndc.y - 0.25).abs() < 1.0e-4, "{ndc:?}");
        assert!(ndc.z > 0.0 && ndc.z < 1.0, "{ndc:?}");

        let near = ortho.view_projection() * Vec4::new(0.0, 0.0, 0.4, 1.0);
        let far = ortho.view_projection() * Vec4::new(0.0, 0.0, -0.4, 1.0);
        let near_z = near.z / near.w;
        let far_z = far.z / far.w;
        assert!(
            near_z < far_z,
            "a nearer point must have a smaller clip z: near {near_z} far {far_z}"
        );
    }

    #[test]
    fn oversize_and_empty_are_rejected() {
        assert!(matches!(
            Stage::new(9000, 16),
            Err(ExportError::TooLarge {
                width: 9000,
                height: 16
            })
        ));
        assert!(matches!(Stage::new(0, 8), Err(ExportError::Empty)));
    }

    #[test]
    fn a_facing_quad_reproduces_the_source() {
        let exporter = exporter();
        let source = quadrants(&exporter);
        let mut stage = Stage::new(32, 32).unwrap();
        let camera = facing_camera();
        // The unit quad scaled by 2 fills the −1..1 orthographic window, so
        // pixel centers land on texel centers.
        let quad = ProjectedQuad::facing(2.0, 2.0, &source);
        let first = stage.project(&exporter, &camera, &[quad]).expect("project");
        let again = stage
            .project(
                &exporter,
                &camera,
                &[ProjectedQuad::facing(2.0, 2.0, &source)],
            )
            .expect("reuse");
        assert_eq!(
            first.texture, again.texture,
            "colour target was reallocated"
        );
        let color = stage.gpu.as_ref().unwrap().color.as_ref().unwrap();
        assert_eq!(color.samples, 4);
        assert!(color._msaa.is_some(), "4× colour attachment missing");
        let msaa = color._msaa.clone();
        let depth = color._depth.clone();
        let _ = stage
            .project(
                &exporter,
                &camera,
                &[ProjectedQuad::facing(2.0, 2.0, &source)],
            )
            .expect("third draw");
        let color = stage.gpu.as_ref().unwrap().color.as_ref().unwrap();
        assert_eq!(color._msaa, msaa, "multisample colour was reallocated");
        assert_eq!(color._depth, depth, "multisample depth was reallocated");
        assert_eq!(first.format, wgpu::TextureFormat::Rgba16Float);
        let image = stage.read(&exporter, &again).expect("read");
        let mut expected = RgbaImage {
            width: 32,
            height: 32,
            rgba: vec![0; 32 * 32 * 4],
        };
        for y in 0..32 {
            for x in 0..32 {
                let color = match (x < 16, y < 16) {
                    (true, true) => [255, 0, 0, 255],
                    (false, true) => [0, 255, 0, 255],
                    (true, false) => [0, 0, 255, 255],
                    (false, false) => [255, 255, 0, 255],
                };
                let index = ((y * 32 + x) * 4) as usize;
                expected.rgba[index..index + 4].copy_from_slice(&color);
            }
        }
        let worst = max_channel_delta(&image, &expected).expect("same size");
        assert!(
            worst <= DEFAULT_CHANNEL_TOLERANCE,
            "identity differed by {worst}, tolerance {DEFAULT_CHANNEL_TOLERANCE}"
        );
        let _ = exporter.device();
    }

    #[test]
    fn a_yaw_is_perspective_correct() {
        let exporter = exporter();
        let source = quadrants(&exporter);
        let mut stage = Stage::new(64, 64).unwrap();
        let camera = Camera::new(
            Camera::perspective(std::f32::consts::FRAC_PI_3, 1.0, 0.1, 20.0),
            Camera::look_at(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO, Vec3::Y),
        );
        let model = Mat4::from_rotation_y(0.7) * Mat4::from_scale(Vec3::new(2.0, 2.0, 1.0));
        let frame = stage
            .project(
                &exporter,
                &camera,
                &[ProjectedQuad::from_frame(model, &source)],
            )
            .expect("project");
        let image = stage.read(&exporter, &frame).expect("read");
        let inv = camera.view_projection().inverse();
        let mut near_side = 0;
        let mut far_side = 0;
        let mut checked = 0;
        for y in 16..48 {
            for x in 8..56 {
                let ndc_x = (x as f32 + 0.5) / 64.0 * 2.0 - 1.0;
                let ndc_y = 1.0 - (y as f32 + 0.5) / 64.0 * 2.0;
                let Some((uv, depth)) = ray_uv(inv, model, ndc_x, ndc_y) else {
                    continue;
                };
                if uv[0] < 0.2 || uv[0] > 0.8 || uv[1] < 0.2 || uv[1] > 0.8 {
                    continue;
                }
                if (uv[0] - 0.5).abs() < 0.12 || (uv[1] - 0.5).abs() < 0.12 {
                    continue;
                }
                let expected = match (uv[0] < 0.5, uv[1] < 0.5) {
                    (true, true) => [255, 0, 0, 255],
                    (false, true) => [0, 255, 0, 255],
                    (true, false) => [0, 0, 255, 255],
                    (false, false) => [255, 255, 0, 255],
                };
                within(&image, x, y, expected);
                checked += 1;
                if uv[0] < 0.5 {
                    near_side += 1;
                } else {
                    far_side += 1;
                }
                let _ = depth;
            }
        }
        assert!(checked > 40, "checked {checked}");
        assert!(
            near_side > far_side,
            "the near half should cover more pixels: near {near_side} far {far_side}"
        );
    }

    fn ray_uv(inv: Mat4, model: Mat4, ndc_x: f32, ndc_y: f32) -> Option<([f32; 2], f32)> {
        let near = inv * Vec4::new(ndc_x, ndc_y, 0.0, 1.0);
        let far = inv * Vec4::new(ndc_x, ndc_y, 1.0, 1.0);
        let near = near.truncate() / near.w;
        let far = far.truncate() / far.w;
        let to_local = model.inverse();
        let local_o = to_local.transform_point3(near);
        let local_d = to_local.transform_vector3(far - near);
        if local_d.z.abs() < 1.0e-6 {
            return None;
        }
        let t = -local_o.z / local_d.z;
        if !(0.0..=1.0).contains(&t) {
            return None;
        }
        let hit = local_o + local_d * t;
        let uv = [hit.x + 0.5, 0.5 - hit.y];
        if !(0.0..=1.0).contains(&uv[0]) || !(0.0..=1.0).contains(&uv[1]) {
            return None;
        }
        let world = model.transform_point3(hit);
        Some((uv, world.z))
    }

    #[test]
    fn depth_keeps_the_near_quad() {
        let exporter = exporter();
        let red = solid(&exporter, [1.0, 0.0, 0.0, 1.0]);
        let blue = solid(&exporter, [0.0, 0.0, 1.0, 1.0]);
        let mut stage = Stage::new(16, 16).unwrap();
        let camera = facing_camera();
        let far = ProjectedQuad::from_frame(
            Mat4::from_translation(Vec3::new(0.0, 0.0, -0.4)) * Mat4::from_scale(Vec3::splat(1.6)),
            &blue,
        );
        let near = ProjectedQuad::from_frame(
            Mat4::from_translation(Vec3::new(0.0, 0.0, 0.4)) * Mat4::from_scale(Vec3::splat(1.2)),
            &red,
        );
        // The near quad is submitted second. Depth, not order, has to keep it.
        let frame = stage
            .project(&exporter, &camera, &[far, near])
            .expect("project");
        let image = stage.read(&exporter, &frame).expect("read");
        within(&image, 8, 8, [255, 0, 0, 255]);
    }

    #[test]
    fn a_tilted_silhouette_has_fractional_coverage() {
        let exporter = exporter();
        let source = solid(&exporter, [1.0, 0.0, 0.0, 1.0]);
        let mut stage = Stage::new(96, 96).unwrap();
        let camera = Camera::new(
            Camera::perspective(std::f32::consts::FRAC_PI_3, 1.0, 0.1, 20.0),
            Camera::look_at(Vec3::new(0.0, 0.0, 3.2), Vec3::ZERO, Vec3::Y),
        );
        let model = Mat4::from_rotation_y(0.65) * Mat4::from_scale(Vec3::new(1.5, 1.5, 1.0));
        let frame = stage
            .project(
                &exporter,
                &camera,
                &[ProjectedQuad::from_frame(model, &source)],
            )
            .expect("project");
        assert_eq!(
            stage.samples(),
            Some(Stage::DEFAULT_SAMPLES),
            "Rgba16Float should resolve at {}×",
            Stage::DEFAULT_SAMPLES
        );
        let image = stage.read(&exporter, &frame).expect("read");
        let fractional = coverage_span(&image);
        assert!(
            fractional > 8,
            "4× silhouette should leave partial alpha, found {fractional} pixels"
        );

        let mut flat = Stage::new(96, 96).unwrap().with_samples(1);
        let frame = flat
            .project(
                &exporter,
                &camera,
                &[ProjectedQuad::from_frame(model, &source)],
            )
            .expect("project");
        assert_eq!(flat.samples(), Some(1));
        let image = flat.read(&exporter, &frame).expect("read");
        assert_eq!(
            coverage_span(&image),
            0,
            "one sample has no partial coverage"
        );
    }

    fn coverage_span(image: &RgbaImage) -> usize {
        let mut partial = 0;
        for y in 0..image.height {
            for x in 0..image.width {
                let alpha = pixel(image, x, y)[3];
                if alpha > 0 && alpha < 255 {
                    partial += 1;
                }
            }
        }
        partial
    }

    #[test]
    fn a_premultiplied_edge_is_not_darkened() {
        let exporter = exporter();
        let blue = solid(&exporter, [0.0, 0.0, 1.0, 1.0]);
        let red = solid(&exporter, [0.5, 0.0, 0.0, 0.5]);
        let mut stage = Stage::new(16, 16).unwrap();
        let camera = facing_camera();
        let background = ProjectedQuad::from_frame(
            Mat4::from_translation(Vec3::new(0.0, 0.0, -0.2)) * Mat4::from_scale(Vec3::splat(2.0)),
            &blue,
        );
        let edge = ProjectedQuad::from_frame(
            Mat4::from_translation(Vec3::new(0.0, 0.0, 0.2)) * Mat4::from_scale(Vec3::splat(2.0)),
            &red,
        );
        let frame = stage
            .project(&exporter, &camera, &[background, edge.clone()])
            .expect("project");
        let image = stage.read(&exporter, &frame).expect("read");
        // (0.5, 0, 0, 0.5) over (0, 0, 1, 1) is (0.5, 0, 0.5, 1).
        // Multiplying rgb by alpha again would land near (0.25, 0, 0.5, 1).
        let red_byte = srgb8(0.5);
        let dark = srgb8(0.25);
        within(&image, 8, 8, [red_byte, 0, red_byte, 255]);
        let sample = pixel(&image, 8, 8);
        assert!(
            sample[0].abs_diff(dark) > DEFAULT_CHANNEL_TOLERANCE,
            "edge was darkened to {sample:?}"
        );

        let alone = stage.project(&exporter, &camera, &[edge]).expect("clear");
        let clear = stage.read(&exporter, &alone).expect("read");
        let coverage = (0.5_f32 * 255.0).round() as u8;
        within(&clear, 8, 8, [red_byte, 0, 0, coverage]);
    }

    #[test]
    fn a_closed_lens_has_no_circle_of_confusion() {
        let camera = Camera::new(Mat4::IDENTITY, Mat4::IDENTITY);
        assert!(camera.circle_of_confusion(4.0, 128.0) < 1.0e-3);
        assert!((camera.linear_depth(Vec3::new(0.0, 0.0, -2.0)) - 2.0).abs() < 1.0e-5);
        let lens = Lens {
            focus: 5.0,
            aperture: 2.0,
            focal_length: 1.0,
            fov_y: 1.0,
        };
        let camera = camera.with_lens(lens);
        assert!(camera.circle_of_confusion(5.0, 64.0).abs() < 1.0e-4);
        let away = camera.circle_of_confusion(8.0, 64.0);
        assert!(away > 1.0, "{away}");
        assert_eq!(camera.lens().focus, 5.0);
    }

    #[test]
    fn linear_depth_matches_the_camera() {
        let exporter = exporter();
        let source = solid(&exporter, [1.0, 0.0, 0.0, 1.0]);
        let mut stage = Stage::new(16, 16).unwrap();
        let camera = facing_camera();
        let frame = stage
            .project(
                &exporter,
                &camera,
                &[ProjectedQuad::facing(2.0, 2.0, &source)],
            )
            .expect("project");
        let depth = stage.linear_depth().expect("sampleable depth");
        assert_eq!(depth.format, wgpu::TextureFormat::Rgba16Float);
        assert_eq!(depth.texture.sample_count(), 1);
        let again = stage
            .project(
                &exporter,
                &camera,
                &[ProjectedQuad::facing(2.0, 2.0, &source)],
            )
            .expect("reuse");
        assert_eq!(frame.texture, again.texture);
        assert_eq!(
            stage.linear_depth().unwrap().texture,
            depth.texture,
            "linear depth was reallocated"
        );
        let image = stage.read_depth(&exporter, &again).expect("depth");
        let index = ((8 * image.width + 8) * 4) as usize;
        let coverage = image.rgba[index + 1];
        assert!((coverage - 1.0).abs() < 0.02, "center coverage {coverage}");
        let distance = image.rgba[index] / coverage;
        let expected = camera.linear_depth(Vec3::ZERO);
        assert!(
            (distance - expected).abs() < 0.02,
            "distance {distance} expected {expected}"
        );
    }
}
