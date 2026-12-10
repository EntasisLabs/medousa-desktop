//! Post chain for a projective stage frame.
//!
//! Feature `capture` gates this module. The input is a
//! [`crate::stage::StageFrame`] plus the sampleable linear depth from
//! [`crate::stage::Stage::linear_depth`]. Every intermediate target is
//! premultiplied linear `Rgba16Float`. Only [`crate::post::PostChain::read`] encodes 8-bit
//! sRGB.
//!
//! The order is fixed:
//!
//! 1. **Depth of field.** A golden-angle (Vogel) spiral gather, 256 taps by
//!    default. The radius is [`crate::stage::Camera::circle_of_confusion`],
//!    clamped to the longer side of the destination. Samples behind the
//!    center pixel are rejected, so a background does not bleed onto a
//!    nearer surface. Half resolution is off unless
//!    [`crate::post::DepthOfField::half_resolution`] is set: the gather then runs on a
//!    half-size target (the circle keeps the same size in UV) and a bilinear
//!    upsample brings it back.
//! 2. **Bloom.** A soft-knee threshold, then a half-resolution dual-filter
//!    pyramid. The composite adds the bloom's rgb and keeps the base alpha.
//! 3. **Subpixel mask.** An RGB stripe, aperture grille, or slot mask on the
//!    output pixel grid. Off unless [`crate::post::PostConfig::subpixel`] is set.
//! 4. **Tonemap.** Uncharted 2 / Hable, with a configurable shoulder, then
//!    vignette and grain. This is the last pass. Grain is an integer hash of
//!    the pixel, the frame index, and [`crate::post::Tonemap::seed`]. It does not read the
//!    wall clock.
//!
//! [`crate::post::PostChain`] keeps its scratch targets, the bloom pyramid, and the
//! half-resolution depth-of-field target. An unchanged size and pyramid does
//! not allocate them again. [`crate::DEFAULT_CHANNEL_TOLERANCE`] is the usual
//! limit when an sRGB readback is compared with another 8-bit image. The
//! comparison takes the limit as an argument.
//!
//! The hardware depth buffer is not sampled. It is multisampled, and wgpu has
//! no depth resolve. The stage writes linear distance into a second colour
//! target and resolves that. See [`crate::stage::StageDepth`].

use std::num::NonZeroU64;

use crate::export::{aligned_row, check_size, decode_linear_image, map_buffer, ExportError};
use crate::stage::{Camera, StageDepth, StageFrame, COLOR_FORMAT};
use crate::Exporter;

const ALIGN: u64 = 256;
const MAX_BLOOM: u32 = Bloom::MAX_LEVELS;

/// Which passes run. `None` skips that pass. The order above does not change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PostConfig {
    /// Depth of field. `None` copies the stage colour through.
    pub dof: Option<DepthOfField>,
    /// Bloom. `None` adds no light.
    pub bloom: Option<Bloom>,
    /// Subpixel mask. `None` leaves the pixel grid alone. This is the default.
    pub subpixel: Option<SubpixelMask>,
    /// Tonemap, vignette, and grain. `None` leaves linear colour as it is.
    pub tonemap: Option<Tonemap>,
}

/// Vogel gather. [`Self::DEFAULT_TAPS`] is 256. Counts above
/// [`Self::MAX_TAPS`] are clamped.
#[derive(Clone, Debug, PartialEq)]
pub struct DepthOfField {
    /// Spiral samples. Clamped to `1..=MAX_TAPS` when the pass runs.
    pub taps: u32,
    /// Gather at half resolution, then bilinearly upsample.
    ///
    /// The circle of confusion is computed for the half-size image, so its
    /// UV radius matches a full-resolution gather. The upsample adds about a
    /// pixel of blur on top of that.
    pub half_resolution: bool,
}

impl DepthOfField {
    /// Default spiral sample count.
    pub const DEFAULT_TAPS: u32 = 256;
    /// Largest spiral the shader loops over.
    pub const MAX_TAPS: u32 = 256;

    /// [`Self::DEFAULT_TAPS`] at full resolution.
    pub fn new() -> Self {
        Self::default()
    }
}

impl Default for DepthOfField {
    fn default() -> Self {
        Self {
            taps: Self::DEFAULT_TAPS,
            half_resolution: false,
        }
    }
}

/// Soft-knee threshold and a half-resolution dual-filter pyramid.
///
/// The first downsample thresholds every tap, then averages. Later levels
/// only average. Upsamples are normalized tents added onto the finer level.
/// The composite is `base.rgb + bloom.rgb * intensity`, with `base.a` kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Bloom {
    /// Linear luminance where the response reaches the hard excess.
    /// The default is 1.
    pub threshold: f32,
    /// Half-width of the quadratic knee, in the same units. Zero is a hard cut.
    /// The default is 0.5, so a threshold of 1 starts fading in at 0.5.
    pub knee: f32,
    /// Scale on the added bloom. The default is 0.5.
    pub intensity: f32,
    /// Multiplier on the dual-filter sample offset. The default is 1.
    pub radius: f32,
    /// Pyramid depth. The first level is half the frame. Clamped to
    /// `1..=MAX_LEVELS`. The chain stops early at 1×1.
    pub levels: u32,
}

impl Bloom {
    /// Default pyramid depth.
    pub const DEFAULT_LEVELS: u32 = 5;
    /// Largest pyramid the chain will allocate.
    pub const MAX_LEVELS: u32 = 8;

    /// Defaults: threshold 1, knee 0.5, intensity 0.5, radius 1, five levels.
    pub fn new() -> Self {
        Self::default()
    }
}

impl Default for Bloom {
    fn default() -> Self {
        Self {
            threshold: 1.0,
            knee: 0.5,
            intensity: 0.5,
            radius: 1.0, // design-lint: Bloom texel scale, not a corner radius.
            levels: Self::DEFAULT_LEVELS,
        }
    }
}

/// Pixel-grid mask. One triad is `pitch` pixels wide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SubpixelPattern {
    /// Vertical RGB stripes, no gap. The mask is multiplied by 3 so three
    /// pixels average back to the source.
    #[default]
    Stripe,
    /// Vertical RGB stripes with a dark gap between phosphors.
    ApertureGrille,
    /// The grille broken into horizontal slots.
    Slot,
}

/// Subpixel mask. Present on [`PostConfig`] only when the pass should run.
#[derive(Clone, Debug, PartialEq)]
pub struct SubpixelMask {
    /// Stripe, grille, or slot.
    pub pattern: SubpixelPattern,
    /// 0 leaves the colour alone. 1 replaces it with the masked colour.
    pub strength: f32,
    /// Width of one RGB triad, in pixels. Values below 1 are treated as 1.
    pub pitch: f32,
}

impl Default for SubpixelMask {
    fn default() -> Self {
        Self {
            pattern: SubpixelPattern::Stripe,
            strength: 1.0,
            pitch: 3.0,
        }
    }
}

impl SubpixelMask {
    /// Full-strength RGB stripe with a 3-pixel pitch.
    pub fn new() -> Self {
        Self::default()
    }
}

/// Filmic tonemap, vignette, and grain. Last pass before the sRGB encode.
///
/// The curve is the Uncharted 2 fit (John Hable). [`Self::DEFAULT_SHOULDER`]
/// is 0.22. [`Self::WHITE`] is 11.2, the linear input that maps to 1. The
/// curve is applied to straight colour and then multiplied by coverage again,
/// so a translucent edge keeps its hue.
#[derive(Clone, Debug, PartialEq)]
pub struct Tonemap {
    /// Hable shoulder strength `A`. Larger values lift the lower range and
    /// spend highlight room sooner. Inputs at or below 1 stay on the slope.
    pub shoulder: f32,
    /// Multiplier before the curve. The default is 1.
    pub exposure: f32,
    /// 0 leaves the frame flat. 1 applies the full vignette.
    pub vignette: f32,
    /// Radius, in aspect-corrected NDC, where darkening starts. The default
    /// is 0.75.
    pub vignette_radius: f32,
    /// Width of the vignette falloff. The default is 0.45.
    pub vignette_softness: f32,
    /// 0 disables grain. The default is 0. The factor is `1 + (n - 0.5) * 2 * amount`
    /// on straight rgb.
    pub grain: f32,
    /// Grain cell size in pixels. Values below 1 are treated as 1.
    pub grain_size: f32,
    /// Mixed into the hash with the frame index. The same seed and index
    /// repeat; a different index does not.
    pub seed: u32,
}

impl Tonemap {
    /// Uncharted 2 shoulder coefficient.
    pub const DEFAULT_SHOULDER: f32 = 0.22;
    /// Linear white point of [`filmic_tonemap`].
    pub const WHITE: f32 = 11.2;

    /// Shoulder 0.22, exposure 1, no vignette, no grain, seed 0.
    pub fn new() -> Self {
        Self::default()
    }
}

impl Default for Tonemap {
    fn default() -> Self {
        Self {
            shoulder: Self::DEFAULT_SHOULDER,
            exposure: 1.0,
            vignette: 0.0,
            vignette_radius: 0.75, // design-lint: NDC falloff, not a corner radius.
            vignette_softness: 0.45,
            grain: 0.0,
            grain_size: 1.0,
            seed: 0,
        }
    }
}

/// Uncharted 2 filmic curve. `shoulder` is the Hable `A` coefficient.
///
/// `x <= 0` is 0. Non-finite `x` is 0. The result is clamped to `0..=1`.
/// [`Tonemap::WHITE`] maps to 1, so an input of 1 is still on the slope and
/// is not clipped to a flat shoulder. A non-finite shoulder uses
/// [`Tonemap::DEFAULT_SHOULDER`].
pub fn filmic_tonemap(x: f32, shoulder: f32) -> f32 {
    if !x.is_finite() || x <= 0.0 {
        return 0.0;
    }
    let shoulder = if shoulder.is_finite() {
        shoulder.max(0.0)
    } else {
        Tonemap::DEFAULT_SHOULDER
    };
    let white = hable(Tonemap::WHITE, shoulder);
    if white.abs() < 1.0e-8 {
        return 0.0;
    }
    (hable(x, shoulder) / white).clamp(0.0, 1.0)
}

fn hable(x: f32, shoulder: f32) -> f32 {
    let a = shoulder;
    let b = 0.30;
    let c = 0.10;
    let d = 0.20;
    let e = 0.01;
    let f = 0.30;
    ((x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f)) - e / f
}

/// Reused post targets for one output size.
///
/// [`Self::apply`] does not wait. [`Self::read`] copies and waits. Call both
/// on the exporter that drew the stage, and do not submit on that queue in
/// between.
pub struct PostChain {
    width: u32,
    height: u32,
    config: PostConfig,
    output: usize,
    gpu: Option<PostGpu>,
}

struct PostGpu {
    blit: wgpu::RenderPipeline,
    dof: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    up: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    finish: wgpu::RenderPipeline,
    linear: wgpu::Sampler,
    point: wgpu::Sampler,
    blit_layout: wgpu::BindGroupLayout,
    dof_layout: wgpu::BindGroupLayout,
    down_layout: wgpu::BindGroupLayout,
    up_layout: wgpu::BindGroupLayout,
    composite_layout: wgpu::BindGroupLayout,
    finish_layout: wgpu::BindGroupLayout,
    dof_u: wgpu::Buffer,
    down_u: wgpu::Buffer,
    up_u: wgpu::Buffer,
    composite_u: wgpu::Buffer,
    finish_u: wgpu::Buffer,
    scratch: [Tex; 2],
    bloom: Option<BloomChain>,
    half: Option<Tex>,
    read: wgpu::Buffer,
    stride: u32,
}

struct BloomChain {
    sizes: Vec<(u32, u32)>,
    levels: Vec<BloomLevel>,
}

struct BloomLevel {
    down: Tex,
    up: Tex,
}

struct LevelSnap {
    down_tex: wgpu::Texture,
    down_view: wgpu::TextureView,
    up_tex: wgpu::Texture,
    up_view: wgpu::TextureView,
    width: u32,
    height: u32,
}

struct Tex {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

enum Source {
    Frame,
    Scratch(usize),
}

impl PostChain {
    /// Chain for a `width` by `height` frame. Every pass starts off.
    ///
    /// Fails when the size is empty or above the export cap.
    pub fn new(width: u32, height: u32) -> Result<Self, ExportError> {
        check_size(width, height)?;
        Ok(Self {
            width,
            height,
            config: PostConfig::default(),
            output: 0,
            gpu: None,
        })
    }

    /// Replace the pass selection. The size stays.
    pub fn with_config(mut self, config: PostConfig) -> Self {
        self.config = config;
        self
    }

    /// Replace the pass selection before the next [`Self::apply`].
    pub fn set_config(&mut self, config: PostConfig) {
        self.config = config;
    }

    /// Passes selected for the next [`Self::apply`].
    pub fn config(&self) -> &PostConfig {
        &self.config
    }

    /// Output size in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Run the chain. `frame_index` and [`Tonemap::seed`] seed the grain.
    ///
    /// `frame` and `depth` must be this chain's size and single-sample
    /// `Rgba16Float`. A different size is [`ExportError::Mismatch`] and does
    /// not rebuild the targets. The returned frame is owned by the chain and
    /// reused on the next call that writes the same scratch target.
    pub fn apply(
        &mut self,
        exporter: &Exporter,
        frame: &StageFrame,
        depth: &StageDepth,
        camera: &Camera,
        frame_index: u64,
    ) -> Result<StageFrame, ExportError> {
        let _guard = crate::export::headless_gpu_lock();
        if frame.width != self.width || frame.height != self.height {
            return Err(self.mismatch(frame.width, frame.height));
        }
        if depth.width != self.width || depth.height != self.height {
            return Err(self.mismatch(depth.width, depth.height));
        }
        if frame.format != COLOR_FORMAT || depth.format != COLOR_FORMAT {
            return Err(ExportError::Format);
        }
        if frame.texture.sample_count() != 1 || depth.texture.sample_count() != 1 {
            return Err(ExportError::Format);
        }
        self.ensure(exporter);
        let mut encoder =
            exporter
                .device()
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("post"),
                });
        let mut source = Source::Frame;
        if self.config.dof.is_some() {
            self.record_dof(exporter, &mut encoder, frame, depth, camera);
            source = Source::Scratch(0);
        }
        if self.config.bloom.is_some() {
            let dest = other(&source);
            self.record_bloom(exporter, &mut encoder, frame, &source, dest);
            source = Source::Scratch(dest);
        }
        if self.config.subpixel.is_some() || self.config.tonemap.is_some() {
            let dest = other(&source);
            self.record_finish(exporter, &mut encoder, frame, &source, dest, frame_index);
            source = Source::Scratch(dest);
        }
        if matches!(source, Source::Frame) {
            let gpu = self.gpu.as_ref().expect("post gpu");
            copy_tex(
                &mut encoder,
                &frame.texture,
                &gpu.scratch[0].texture,
                self.width,
                self.height,
            );
            source = Source::Scratch(0);
        }
        self.output = match source {
            Source::Scratch(index) => index,
            Source::Frame => 0,
        };
        exporter.queue().submit(Some(encoder.finish()));
        Ok(self.output_frame())
    }

    /// Encode `frame` to 8-bit sRGB. `frame` must be the last [`Self::apply`].
    pub fn read(
        &self,
        exporter: &Exporter,
        frame: &StageFrame,
    ) -> Result<crate::RgbaImage, ExportError> {
        let bytes = self.map_output(exporter, frame)?;
        Ok(decode_linear_image(frame.width, frame.height, self.stride(), &bytes).0)
    }

    /// `frame` as premultiplied linear channels. `frame` must be the last
    /// [`Self::apply`].
    pub fn read_linear(
        &self,
        exporter: &Exporter,
        frame: &StageFrame,
    ) -> Result<crate::LinearImage, ExportError> {
        let bytes = self.map_output(exporter, frame)?;
        Ok(decode_linear_image(frame.width, frame.height, self.stride(), &bytes).1)
    }

    fn mismatch(&self, width: u32, height: u32) -> ExportError {
        ExportError::Mismatch {
            expected_width: self.width,
            expected_height: self.height,
            width,
            height,
        }
    }

    fn stride(&self) -> u32 {
        self.gpu.as_ref().map(|gpu| gpu.stride).unwrap_or(0)
    }

    fn output_frame(&self) -> StageFrame {
        let tex = &self.gpu.as_ref().expect("post gpu").scratch[self.output];
        StageFrame {
            texture: tex.texture.clone(),
            view: tex.view.clone(),
            width: tex.width,
            height: tex.height,
            format: COLOR_FORMAT,
        }
    }

    fn ensure(&mut self, exporter: &Exporter) {
        if self.gpu.is_none() {
            self.gpu = Some(PostGpu::new(exporter.device(), self.width, self.height));
        }
        let levels = self
            .config
            .bloom
            .as_ref()
            .map(|bloom| bloom.levels.clamp(1, MAX_BLOOM))
            .unwrap_or(0);
        let half = self
            .config
            .dof
            .as_ref()
            .is_some_and(|dof| dof.half_resolution);
        let gpu = self.gpu.as_mut().expect("post gpu");
        if half && gpu.half.is_none() {
            gpu.half = Some(color_tex(
                exporter.device(),
                "post-dof-half",
                (self.width / 2).max(1),
                (self.height / 2).max(1),
            ));
        }
        if levels > 0 {
            let sizes = bloom_sizes(self.width, self.height, levels);
            let rebuild = gpu.bloom.as_ref().is_none_or(|chain| chain.sizes != sizes);
            if rebuild {
                gpu.bloom = Some(BloomChain::allocate(exporter.device(), sizes));
            }
        }
    }

    fn record_dof(
        &self,
        exporter: &Exporter,
        encoder: &mut wgpu::CommandEncoder,
        frame: &StageFrame,
        depth: &StageDepth,
        camera: &Camera,
    ) {
        let gpu = self.gpu.as_ref().expect("post gpu");
        let dof = self.config.dof.as_ref().expect("dof");
        let taps = dof.taps.clamp(1, DepthOfField::MAX_TAPS);
        let (dest, dest_w, dest_h) = if dof.half_resolution {
            let half = gpu.half.as_ref().expect("half target");
            (half.view.clone(), half.width, half.height)
        } else {
            (gpu.scratch[0].view.clone(), self.width, self.height)
        };
        let scale = camera.coc_scale(dest_h as f32);
        let limit = dest_w.max(dest_h) as f32;
        write_words(
            exporter.queue(),
            &gpu.dof_u,
            0,
            &[
                finite(camera.lens().focus, 1.0),
                finite(camera.lens().focal_length, 0.05),
                if scale.is_finite() { scale } else { 0.0 },
                limit,
                dest_w as f32,
                dest_h as f32,
            ],
            &[taps, 0],
        );
        let bind = dof_bind(
            exporter.device(),
            &gpu.dof_layout,
            &frame.view,
            &depth.view,
            &gpu.linear,
            &gpu.point,
            &gpu.dof_u,
        );
        draw(
            encoder,
            "post-dof",
            &gpu.dof,
            &dest,
            &bind,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        if dof.half_resolution {
            let half = gpu.half.as_ref().expect("half target").view.clone();
            let full = gpu.scratch[0].view.clone();
            let bind = tex_bind(exporter.device(), &gpu.blit_layout, &half, &gpu.linear);
            draw(
                encoder,
                "post-dof-up",
                &gpu.blit,
                &full,
                &bind,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
        }
    }

    fn record_bloom(
        &self,
        exporter: &Exporter,
        encoder: &mut wgpu::CommandEncoder,
        frame: &StageFrame,
        source: &Source,
        dest: usize,
    ) {
        let gpu = self.gpu.as_ref().expect("post gpu");
        let bloom = self.config.bloom.as_ref().expect("bloom");
        let src_view = source_view(gpu, frame, source);
        let (src_w, src_h) = source_size(gpu, frame, source);
        let levels = bloom_snapshot(gpu);
        let threshold = finite(bloom.threshold, 1.0);
        let knee = finite(bloom.knee, 0.5).max(0.0);
        let radius = {
            let radius = finite(bloom.radius, 1.0);
            if radius < 0.0 {
                1.0
            } else {
                radius
            }
        };
        let intensity = finite(bloom.intensity, 0.5);
        for index in 0..levels.len() {
            let (texel_w, texel_h, view) = if index == 0 {
                (src_w, src_h, src_view.clone())
            } else {
                (
                    levels[index - 1].width,
                    levels[index - 1].height,
                    levels[index - 1].down_view.clone(),
                )
            };
            let dest_view = levels[index].down_view.clone();
            write_words(
                exporter.queue(),
                &gpu.down_u,
                ALIGN * index as u64,
                &[
                    threshold,
                    knee,
                    radius,
                    1.0 / texel_w as f32,
                    1.0 / texel_h as f32,
                    0.0,
                ],
                &[u32::from(index == 0), 0],
            );
            let bind = uniform_bind(
                exporter.device(),
                &gpu.down_layout,
                &view,
                &gpu.linear,
                &gpu.down_u,
                ALIGN * index as u64,
                32,
            );
            draw(
                encoder,
                "post-bloom-down",
                &gpu.down,
                &dest_view,
                &bind,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
        }
        let last = levels.len() - 1;
        copy_tex(
            encoder,
            &levels[last].down_tex,
            &levels[last].up_tex,
            levels[last].width,
            levels[last].height,
        );
        for index in (0..last).rev() {
            copy_tex(
                encoder,
                &levels[index].down_tex,
                &levels[index].up_tex,
                levels[index].width,
                levels[index].height,
            );
            let finer = levels[index + 1].up_view.clone();
            let finer_w = levels[index + 1].width;
            let finer_h = levels[index + 1].height;
            let dest_view = levels[index].up_view.clone();
            write_words(
                exporter.queue(),
                &gpu.up_u,
                ALIGN * index as u64,
                &[radius, 1.0 / finer_w as f32, 1.0 / finer_h as f32, 0.0],
                &[],
            );
            let bind = uniform_bind(
                exporter.device(),
                &gpu.up_layout,
                &finer,
                &gpu.linear,
                &gpu.up_u,
                ALIGN * index as u64,
                16,
            );
            draw(
                encoder,
                "post-bloom-up",
                &gpu.up,
                &dest_view,
                &bind,
                wgpu::LoadOp::Load,
            );
        }
        let bloom_view = levels[0].up_view.clone();
        let dest_view = gpu.scratch[dest].view.clone();
        write_words(
            exporter.queue(),
            &gpu.composite_u,
            0,
            &[intensity, 0.0, 0.0, 0.0],
            &[],
        );
        let bind = composite_bind(
            exporter.device(),
            &gpu.composite_layout,
            &src_view,
            &bloom_view,
            &gpu.linear,
            &gpu.composite_u,
        );
        draw(
            encoder,
            "post-bloom-add",
            &gpu.composite,
            &dest_view,
            &bind,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
    }

    fn record_finish(
        &self,
        exporter: &Exporter,
        encoder: &mut wgpu::CommandEncoder,
        frame: &StageFrame,
        source: &Source,
        dest: usize,
        frame_index: u64,
    ) {
        let gpu = self.gpu.as_ref().expect("post gpu");
        let tone = self.config.tonemap.clone().unwrap_or_default();
        let (subpixel_on, pattern, strength, pitch) = match &self.config.subpixel {
            Some(mask) => (
                1,
                pattern_id(mask.pattern),
                finite(mask.strength, 0.0),
                finite(mask.pitch, 3.0).max(1.0),
            ),
            None => (0, 0, 0.0, 3.0),
        };
        let tonemap_on = u32::from(self.config.tonemap.is_some());
        let shoulder = if tone.shoulder.is_finite() {
            tone.shoulder.max(0.0)
        } else {
            Tonemap::DEFAULT_SHOULDER
        };
        write_words(
            exporter.queue(),
            &gpu.finish_u,
            0,
            &[
                strength,
                pitch,
                shoulder,
                finite(tone.exposure, 1.0),
                finite(tone.vignette, 0.0),
                finite(tone.vignette_radius, 0.75),
                finite(tone.vignette_softness, 0.45).max(1.0e-4),
                finite(tone.grain, 0.0),
                finite(tone.grain_size, 1.0).max(1.0),
                self.width as f32,
                self.height as f32,
            ],
            &[
                pattern,
                subpixel_on,
                tonemap_on,
                tone.seed,
                frame_word(frame_index),
            ],
        );
        let view = source_view(gpu, frame, source);
        let dest_view = gpu.scratch[dest].view.clone();
        let bind = uniform_bind(
            exporter.device(),
            &gpu.finish_layout,
            &view,
            &gpu.linear,
            &gpu.finish_u,
            0,
            64,
        );
        draw(
            encoder,
            "post-finish",
            &gpu.finish,
            &dest_view,
            &bind,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
    }

    fn map_output(&self, exporter: &Exporter, frame: &StageFrame) -> Result<Vec<u8>, ExportError> {
        let _guard = crate::export::headless_gpu_lock();
        let gpu = self.gpu.as_ref().ok_or(ExportError::Device)?;
        let texture = gpu.scratch[self.output].texture.clone();
        if texture != frame.texture {
            return Err(ExportError::Device);
        }
        let mut encoder =
            exporter
                .device()
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("post-read"),
                });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &gpu.read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(gpu.stride),
                    rows_per_image: Some(self.height),
                },
            },
            extent(self.width, self.height),
        );
        exporter.queue().submit(Some(encoder.finish()));
        map_buffer(exporter.device(), &gpu.read)
    }
}

impl PostGpu {
    fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let blit_shader = shader(device, "post-blit", BLIT_SHADER);
        let dof_shader = shader(device, "post-dof", DOF_SHADER);
        let down_shader = shader(device, "post-down", DOWN_SHADER);
        let up_shader = shader(device, "post-up", UP_SHADER);
        let composite_shader = shader(device, "post-composite", COMPOSITE_SHADER);
        let finish_shader = shader(device, "post-finish", FINISH_SHADER);
        let blit_layout = tex_layout(device, "post-blit", 0);
        let dof_layout = dof_layout(device);
        let down_layout = uniform_layout(device, "post-down", 32);
        let up_layout = uniform_layout(device, "post-up", 16);
        let composite_layout = composite_layout(device);
        let finish_layout = uniform_layout(device, "post-finish", 64);
        let linear = sampler(device, "post-linear", wgpu::FilterMode::Linear);
        let point = sampler(device, "post-point", wgpu::FilterMode::Nearest);
        Self {
            blit: pipeline(device, "post-blit", &blit_layout, &blit_shader, None),
            dof: pipeline(device, "post-dof", &dof_layout, &dof_shader, None),
            down: pipeline(device, "post-down", &down_layout, &down_shader, None),
            up: pipeline(
                device,
                "post-up",
                &up_layout,
                &up_shader,
                Some(additive_color()),
            ),
            composite: pipeline(
                device,
                "post-composite",
                &composite_layout,
                &composite_shader,
                None,
            ),
            finish: pipeline(device, "post-finish", &finish_layout, &finish_shader, None),
            linear,
            point,
            blit_layout,
            dof_layout,
            down_layout,
            up_layout,
            composite_layout,
            finish_layout,
            dof_u: uniform_buffer(device, "post-dof", ALIGN),
            down_u: uniform_buffer(device, "post-down", ALIGN * u64::from(MAX_BLOOM)),
            up_u: uniform_buffer(device, "post-up", ALIGN * u64::from(MAX_BLOOM)),
            composite_u: uniform_buffer(device, "post-composite", ALIGN),
            finish_u: uniform_buffer(device, "post-finish", ALIGN),
            scratch: [
                color_tex(device, "post-a", width, height),
                color_tex(device, "post-b", width, height),
            ],
            bloom: None,
            half: None,
            stride: aligned_row(width.saturating_mul(8)),
            read: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("post-read"),
                size: u64::from(aligned_row(width.saturating_mul(8))) * u64::from(height),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
        }
    }
}

impl BloomChain {
    fn allocate(device: &wgpu::Device, sizes: Vec<(u32, u32)>) -> Self {
        let levels = sizes
            .iter()
            .map(|&(width, height)| BloomLevel {
                down: color_tex(device, "post-bloom-down", width, height),
                up: color_tex(device, "post-bloom-up", width, height),
            })
            .collect();
        Self { sizes, levels }
    }
}

fn other(source: &Source) -> usize {
    match source {
        Source::Frame | Source::Scratch(1) => 0,
        Source::Scratch(0) => 1,
        Source::Scratch(_) => 0,
    }
}

fn bloom_snapshot(gpu: &PostGpu) -> Vec<LevelSnap> {
    gpu.bloom
        .as_ref()
        .expect("bloom chain")
        .levels
        .iter()
        .map(|level| LevelSnap {
            down_tex: level.down.texture.clone(),
            down_view: level.down.view.clone(),
            up_tex: level.up.texture.clone(),
            up_view: level.up.view.clone(),
            width: level.down.width,
            height: level.down.height,
        })
        .collect()
}

fn source_view(gpu: &PostGpu, frame: &StageFrame, source: &Source) -> wgpu::TextureView {
    match source {
        Source::Frame => frame.view.clone(),
        Source::Scratch(index) => gpu.scratch[*index].view.clone(),
    }
}

fn source_size(gpu: &PostGpu, frame: &StageFrame, source: &Source) -> (u32, u32) {
    match source {
        Source::Frame => (frame.width, frame.height),
        Source::Scratch(index) => (gpu.scratch[*index].width, gpu.scratch[*index].height),
    }
}

fn finite(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

fn frame_word(index: u64) -> u32 {
    let low = index as u32;
    let high = (index >> 32) as u32;
    low ^ high.rotate_left(16)
}

fn pattern_id(pattern: SubpixelPattern) -> u32 {
    match pattern {
        SubpixelPattern::Stripe => 0,
        SubpixelPattern::ApertureGrille => 1,
        SubpixelPattern::Slot => 2,
    }
}

fn bloom_sizes(width: u32, height: u32, levels: u32) -> Vec<(u32, u32)> {
    let mut sizes = Vec::new();
    let mut w = width;
    let mut h = height;
    for _ in 0..levels {
        w = (w / 2).max(1);
        h = (h / 2).max(1);
        sizes.push((w, h));
        if w == 1 && h == 1 {
            break;
        }
    }
    sizes
}

fn color_tex(device: &wgpu::Device, label: &'static str, width: u32, height: u32) -> Tex {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: extent(width, height),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    Tex {
        texture,
        view,
        width,
        height,
    }
}

fn extent(width: u32, height: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

fn shader(device: &wgpu::Device, label: &str, fragment: &str) -> wgpu::ShaderModule {
    let source = format!("{FULLSCREEN_VS}\n{fragment}");
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

fn sampler(device: &wgpu::Device, label: &str, filter: wgpu::FilterMode) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some(label),
        mag_filter: filter,
        min_filter: filter,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        ..Default::default()
    })
}

fn uniform_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn write_words(
    queue: &wgpu::Queue,
    buffer: &wgpu::Buffer,
    offset: u64,
    floats: &[f32],
    ints: &[u32],
) {
    let mut bytes = Vec::with_capacity((floats.len() + ints.len()) * 4);
    for value in floats {
        bytes.extend(value.to_le_bytes());
    }
    for value in ints {
        bytes.extend(value.to_le_bytes());
    }
    queue.write_buffer(buffer, offset, &bytes);
}

fn tex_layout(device: &wgpu::Device, label: &str, _uniform: u64) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[texture_entry(0), sampler_entry(1, true)],
    })
}

fn uniform_layout(device: &wgpu::Device, label: &str, size: u64) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[
            texture_entry(0),
            sampler_entry(1, true),
            uniform_entry(2, size),
        ],
    })
}

fn dof_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("post-dof"),
        entries: &[
            texture_entry(0),
            texture_entry(1),
            sampler_entry(2, true),
            sampler_entry(3, false),
            uniform_entry(4, 32),
        ],
    })
}

fn composite_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("post-composite"),
        entries: &[
            texture_entry(0),
            texture_entry(1),
            sampler_entry(2, true),
            uniform_entry(3, 16),
        ],
    })
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32, filtering: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(if filtering {
            wgpu::SamplerBindingType::Filtering
        } else {
            wgpu::SamplerBindingType::NonFiltering
        }),
        count: None,
    }
}

fn uniform_entry(binding: u32, size: u64) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: NonZeroU64::new(size),
        },
        count: None,
    }
}

fn pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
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
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn additive_color() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

fn draw(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    pipeline: &wgpu::RenderPipeline,
    view: &wgpu::TextureView,
    bind: &wgpu::BindGroup,
    load: wgpu::LoadOp<wgpu::Color>,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind, &[]);
    pass.draw(0..3, 0..1);
}

fn tex_bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("post-tex"),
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

fn uniform_bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    buffer: &wgpu::Buffer,
    offset: u64,
    size: u64,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("post-uniform"),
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
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer,
                    offset,
                    size: NonZeroU64::new(size),
                }),
            },
        ],
    })
}

fn dof_bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    color: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    linear: &wgpu::Sampler,
    point: &wgpu::Sampler,
    buffer: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("post-dof"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(color),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(depth),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(linear),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(point),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer,
                    offset: 0,
                    size: NonZeroU64::new(32),
                }),
            },
        ],
    })
}

fn composite_bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    base: &wgpu::TextureView,
    bloom: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    buffer: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("post-composite"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(base),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(bloom),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer,
                    offset: 0,
                    size: NonZeroU64::new(16),
                }),
            },
        ],
    })
}

fn copy_tex(
    encoder: &mut wgpu::CommandEncoder,
    source: &wgpu::Texture,
    dest: &wgpu::Texture,
    width: u32,
    height: u32,
) {
    encoder.copy_texture_to_texture(
        wgpu::TexelCopyTextureInfo {
            texture: source,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyTextureInfo {
            texture: dest,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        extent(width, height),
    );
}

const FULLSCREEN_VS: &str = r#"
struct Vout {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs(@builtin(vertex_index) index: u32) -> Vout {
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
    output.position = vec4<f32>(positions[index], 0.0, 1.0);
    output.uv = uvs[index];
    return output;
}
"#;

const BLIT_SHADER: &str = r#"
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

@fragment
fn fs(input: Vout) -> @location(0) vec4<f32> {
    return textureSampleLevel(tex, samp, input.uv, 0.0);
}
"#;

const DOF_SHADER: &str = r#"
struct DofUniform {
    focus: f32,
    focal: f32,
    scale: f32,
    limit: f32,
    width: f32,
    height: f32,
    taps: u32,
    _pad: u32,
}
@group(0) @binding(0) var color_tex: texture_2d<f32>;
@group(0) @binding(1) var depth_tex: texture_2d<f32>;
@group(0) @binding(2) var linear_samp: sampler;
@group(0) @binding(3) var point_samp: sampler;
@group(0) @binding(4) var<uniform> u: DofUniform;

const GOLDEN_ANGLE: f32 = 2.39996323;

fn view_distance(packed: vec4<f32>) -> f32 {
    if packed.g <= 1.0e-4 {
        return 1.0e4;
    }
    return max(packed.r / packed.g, 0.0);
}

fn coc_of(depth: f32) -> f32 {
    // scale * |focus - depth| / |depth * (focus - focal)|, the pixel half of
    // Camera::circle_of_confusion. `scale` was computed for this target's height.
    if depth <= 0.001 || u.scale <= 0.0 {
        return 0.0;
    }
    let denom = abs(depth * (u.focus - u.focal));
    if denom < 1.0e-6 {
        return 0.0;
    }
    return clamp(u.scale * abs(u.focus - depth) / denom, 0.0, u.limit);
}

@fragment
fn fs(input: Vout) -> @location(0) vec4<f32> {
    let center_depth = view_distance(textureSampleLevel(depth_tex, point_samp, input.uv, 0.0));
    let coc = coc_of(center_depth);
    let center = textureSampleLevel(color_tex, linear_samp, input.uv, 0.0);
    if coc < 0.5 {
        return center;
    }
    var sum = vec4<f32>(0.0);
    var sum_w = 0.0;
    let taps = max(u.taps, 1u);
    for (var i: u32 = 0u; i < 256u; i++) {
        if i >= taps {
            break;
        }
        let fi = f32(i);
        let r = sqrt((fi + 0.5) / f32(taps));
        let theta = fi * GOLDEN_ANGLE;
        let offset = vec2<f32>(cos(theta), sin(theta)) * r * coc;
        let tap_uv = input.uv + offset / vec2<f32>(u.width, u.height);
        let tap_color = textureSampleLevel(color_tex, linear_samp, tap_uv, 0.0);
        let tap_depth = view_distance(textureSampleLevel(depth_tex, point_samp, tap_uv, 0.0));
        // A tap behind the center does not contribute. Foreground taps do,
        // so a near surface can still spill onto the background.
        let bias = max(center_depth, 1.0) * 0.002;
        let behind = smoothstep(center_depth + bias, center_depth + bias * 8.0, tap_depth);
        let w = 1.0 - behind;
        sum = sum + tap_color * w;
        sum_w = sum_w + w;
    }
    if sum_w <= 1.0e-4 {
        return center;
    }
    return sum / sum_w;
}
"#;

const DOWN_SHADER: &str = r#"
struct DownUniform {
    threshold: f32,
    knee: f32,
    radius: f32,
    texel_x: f32,
    texel_y: f32,
    _pad: f32,
    do_threshold: u32,
    _pad2: u32,
}
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> u: DownUniform;

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn soften(c: vec4<f32>) -> vec4<f32> {
    let l = luma(c.rgb);
    if l <= 1.0e-5 {
        return vec4<f32>(0.0);
    }
    var response = 0.0;
    if u.knee <= 1.0e-5 {
        response = max(l - u.threshold, 0.0);
    } else {
        let rq = clamp(l - u.threshold + u.knee, 0.0, 2.0 * u.knee);
        let curved = (rq * rq) / (4.0 * u.knee);
        response = max(max(curved, l - u.threshold), 0.0);
    }
    return vec4<f32>(c.rgb * (response / l), 0.0);
}

fn tap(uv: vec2<f32>) -> vec4<f32> {
    var c = textureSampleLevel(tex, samp, uv, 0.0);
    if u.do_threshold == 1u {
        c = soften(c);
    }
    return c;
}

@fragment
fn fs(input: Vout) -> @location(0) vec4<f32> {
    let t = vec2<f32>(u.texel_x, u.texel_y) * u.radius;
    var c = tap(input.uv) * 4.0;
    c = c + tap(input.uv + vec2<f32>(-1.0, -1.0) * t);
    c = c + tap(input.uv + vec2<f32>(1.0, -1.0) * t);
    c = c + tap(input.uv + vec2<f32>(-1.0, 1.0) * t);
    c = c + tap(input.uv + vec2<f32>(1.0, 1.0) * t);
    return c / 8.0;
}
"#;

const UP_SHADER: &str = r#"
struct UpUniform {
    radius: f32,
    texel_x: f32,
    texel_y: f32,
    _pad: f32,
}
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> u: UpUniform;

@fragment
fn fs(input: Vout) -> @location(0) vec4<f32> {
    let t = vec2<f32>(u.texel_x, u.texel_y) * u.radius;
    var c = vec4<f32>(0.0);
    c = c + textureSampleLevel(tex, samp, input.uv + vec2<f32>(-1.0, -1.0) * t, 0.0);
    c = c + textureSampleLevel(tex, samp, input.uv + vec2<f32>(0.0, -1.0) * t, 0.0) * 2.0;
    c = c + textureSampleLevel(tex, samp, input.uv + vec2<f32>(1.0, -1.0) * t, 0.0);
    c = c + textureSampleLevel(tex, samp, input.uv + vec2<f32>(-1.0, 0.0) * t, 0.0) * 2.0;
    c = c + textureSampleLevel(tex, samp, input.uv, 0.0) * 4.0;
    c = c + textureSampleLevel(tex, samp, input.uv + vec2<f32>(1.0, 0.0) * t, 0.0) * 2.0;
    c = c + textureSampleLevel(tex, samp, input.uv + vec2<f32>(-1.0, 1.0) * t, 0.0);
    c = c + textureSampleLevel(tex, samp, input.uv + vec2<f32>(0.0, 1.0) * t, 0.0) * 2.0;
    c = c + textureSampleLevel(tex, samp, input.uv + vec2<f32>(1.0, 1.0) * t, 0.0);
    return c / 16.0;
}
"#;

const COMPOSITE_SHADER: &str = r#"
struct CompositeUniform {
    intensity: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
}
@group(0) @binding(0) var base_tex: texture_2d<f32>;
@group(0) @binding(1) var bloom_tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
@group(0) @binding(3) var<uniform> u: CompositeUniform;

@fragment
fn fs(input: Vout) -> @location(0) vec4<f32> {
    let base = textureSampleLevel(base_tex, samp, input.uv, 0.0);
    let bloom = textureSampleLevel(bloom_tex, samp, input.uv, 0.0);
    return vec4<f32>(base.rgb + bloom.rgb * u.intensity, base.a);
}
"#;

const FINISH_SHADER: &str = r#"
struct FinishUniform {
    strength: f32,
    pitch: f32,
    shoulder: f32,
    exposure: f32,
    vignette: f32,
    vignette_radius: f32,
    vignette_softness: f32,
    grain: f32,
    grain_size: f32,
    width: f32,
    height: f32,
    pattern: u32,
    subpixel_on: u32,
    tonemap_on: u32,
    seed: u32,
    frame: u32,
}
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> u: FinishUniform;

fn hable(x: f32, shoulder: f32) -> f32 {
    let a = shoulder;
    let b = 0.30;
    let c = 0.10;
    let d = 0.20;
    let e = 0.01;
    let f = 0.30;
    return ((x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f)) - e / f;
}

fn filmic(x: f32) -> f32 {
    let white = hable(11.2, u.shoulder);
    let n = hable(max(x, 0.0), u.shoulder) / max(white, 1.0e-6);
    return clamp(n, 0.0, 1.0);
}

fn hash_u32(x: u32) -> u32 {
    var v = x;
    v = v ^ (v >> 16u);
    v = v * 0x7feb352du;
    v = v ^ (v >> 15u);
    v = v * 0x846ca68bu;
    v = v ^ (v >> 16u);
    return v;
}

fn mask_of(pixel: vec2<f32>) -> vec3<f32> {
    let period = max(u.pitch, 1.0);
    let sx = fract(pixel.x / period);
    let sy = fract(pixel.y / period);
    let band = sx * 3.0;
    var rgb = vec3<f32>(0.0, 0.0, 1.0);
    if band < 1.0 {
        rgb = vec3<f32>(1.0, 0.0, 0.0);
    } else if band < 2.0 {
        rgb = vec3<f32>(0.0, 1.0, 0.0);
    }
    var gap = 1.0;
    let local = fract(band);
    if u.pattern == 1u || u.pattern == 2u {
        gap = smoothstep(0.0, 0.12, local) * smoothstep(1.0, 0.88, local);
    }
    if u.pattern == 2u {
        gap = gap * smoothstep(0.0, 0.18, sy) * smoothstep(1.0, 0.82, sy);
    }
    return rgb * gap * 3.0;
}

fn vignette_of(uv: vec2<f32>) -> f32 {
    var p = uv * 2.0 - 1.0;
    p.x = p.x * (u.width / max(u.height, 1.0));
    let r = length(p);
    let start = u.vignette_radius;
    let end = u.vignette_radius + max(u.vignette_softness, 0.0001);
    let t = clamp((r - start) / (end - start), 0.0, 1.0);
    let fade = t * t * (3.0 - 2.0 * t);
    return 1.0 - fade;
}

fn grain_of(pixel: vec2<f32>) -> f32 {
    let size = max(u.grain_size, 1.0);
    let x = u32(pixel.x / size);
    let y = u32(pixel.y / size);
    let h = hash_u32(x + hash_u32(y + hash_u32(u.frame + hash_u32(u.seed))));
    return f32(h >> 8u) / 16777215.0;
}

@fragment
fn fs(input: Vout) -> @location(0) vec4<f32> {
    var color = textureSampleLevel(tex, samp, input.uv, 0.0);
    if u.subpixel_on == 1u {
        let mask = mask_of(input.position.xy);
        color = vec4<f32>(mix(color.rgb, color.rgb * mask, u.strength), color.a);
    }
    if u.tonemap_on == 1u {
        let coverage = color.a;
        var straight = color.rgb;
        if coverage > 1.0e-4 {
            straight = color.rgb / coverage;
        }
        straight = straight * u.exposure;
        straight = vec3<f32>(filmic(straight.x), filmic(straight.y), filmic(straight.z));
        straight = straight * mix(1.0, vignette_of(input.uv), u.vignette);
        let n = grain_of(input.position.xy);
        straight = straight * (1.0 + (n * 2.0 - 1.0) * u.grain);
        straight = max(straight, vec3<f32>(0.0));
        color = vec4<f32>(straight * coverage, coverage);
    }
    return color;
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::headless_gpu_lock;
    use crate::stage::{Lens, ProjectedQuad, Stage, COLOR_FORMAT};
    use crate::{max_channel_delta, LinearImage, DEFAULT_CHANNEL_TOLERANCE};
    use glam::{Mat4, Vec3};

    fn exporter() -> Exporter {
        Exporter::new().expect("graphics adapter")
    }

    fn f32_to_f16(value: f32) -> u16 {
        let bits = value.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let mant = bits & 0x007f_ffff;
        let exp = ((bits >> 23) & 0xff) as i32;
        if exp == 0xff {
            return sign | 0x7c00 | u16::from(mant != 0);
        }
        let mut half_exp = exp - 127 + 15;
        if half_exp >= 31 {
            return sign | 0x7c00;
        }
        if half_exp <= 0 {
            if half_exp < -10 {
                return sign;
            }
            let mant = mant | 0x0080_0000;
            let shift = (14 - half_exp) as u32;
            let half_mant = mant >> shift;
            let round = (mant >> (shift - 1)) & 1;
            return sign | (half_mant as u16 + round as u16);
        }
        let round = (mant >> 12) & 1;
        let mut half_mant = (mant >> 13) + round;
        if half_mant == 0x400 {
            half_mant = 0;
            half_exp += 1;
        }
        sign | ((half_exp as u16) << 10) | (half_mant as u16)
    }

    fn upload(
        exporter: &Exporter,
        width: u32,
        height: u32,
        pixels: &[[f32; 4]],
    ) -> crate::FrameTexture {
        let _guard = headless_gpu_lock();
        assert_eq!(pixels.len(), (width * height) as usize);
        let mut bytes = Vec::with_capacity(pixels.len() * 8);
        for pixel in pixels {
            for channel in pixel {
                bytes.extend(f32_to_f16(*channel).to_le_bytes());
            }
        }
        let texture = exporter.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("post-test"),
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
        crate::FrameTexture {
            texture,
            view,
            width,
            height,
            format: COLOR_FORMAT,
        }
    }

    fn ortho(eye_z: f32) -> Camera {
        Camera::new(
            Camera::orthographic(-1.0, 1.0, -1.0, 1.0, 0.1, 40.0),
            Camera::look_at(Vec3::new(0.0, 0.0, eye_z), Vec3::ZERO, Vec3::Y),
        )
    }

    fn placed(z: f32, scale: Vec3, frame: &crate::FrameTexture) -> ProjectedQuad {
        ProjectedQuad::from_frame(
            Mat4::from_translation(Vec3::new(0.0, 0.0, z)) * Mat4::from_scale(scale),
            frame,
        )
    }

    struct Shot {
        stage: Stage,
        frame: StageFrame,
        depth: StageDepth,
    }

    fn shoot(exporter: &Exporter, size: u32, camera: &Camera, quads: &[ProjectedQuad]) -> Shot {
        let mut stage = Stage::new(size, size).unwrap().with_samples(1);
        let frame = stage.project(exporter, camera, quads).expect("project");
        let depth = stage.linear_depth().expect("depth");
        Shot {
            stage,
            frame,
            depth,
        }
    }

    fn run(
        chain: &mut PostChain,
        exporter: &Exporter,
        shot: &Shot,
        camera: &Camera,
        index: u64,
    ) -> (crate::RgbaImage, LinearImage) {
        let output = chain
            .apply(exporter, &shot.frame, &shot.depth, camera, index)
            .expect("post");
        let encoded = chain.read(exporter, &output).expect("read");
        let linear = chain.read_linear(exporter, &output).expect("linear");
        (encoded, linear)
    }

    fn at(image: &LinearImage, x: u32, y: u32) -> [f32; 4] {
        let index = ((y * image.width + x) * 4) as usize;
        [
            image.rgba[index],
            image.rgba[index + 1],
            image.rgba[index + 2],
            image.rgba[index + 3],
        ]
    }

    fn luma(pixel: [f32; 4]) -> f32 {
        pixel[0] * 0.2126 + pixel[1] * 0.7152 + pixel[2] * 0.0722
    }

    fn transition_width(image: &LinearImage) -> u32 {
        let y = image.height / 2;
        let mut start = None;
        let mut end = None;
        for x in 0..image.width {
            let value = luma(at(image, x, y));
            if (0.1..0.9).contains(&value) {
                if start.is_none() {
                    start = Some(x);
                }
                end = Some(x);
            }
        }
        match (start, end) {
            (Some(a), Some(b)) => b - a + 1,
            _ => 0,
        }
    }

    fn lens(focus: f32, aperture: f32) -> Lens {
        Lens {
            focus,
            aperture,
            focal_length: 1.0,
            fov_y: 1.0,
        }
    }

    #[test]
    fn half_float_matches_known_values() {
        assert_eq!(f32_to_f16(0.0), 0);
        assert_eq!(f32_to_f16(0.25), 0x3400);
        assert_eq!(f32_to_f16(0.5), 0x3800);
        assert_eq!(f32_to_f16(1.0), 0x3c00);
        assert_eq!(f32_to_f16(2.0), 0x4000);
        assert_eq!(f32_to_f16(4.0), 0x4400);
        assert_eq!(f32_to_f16(8.0), 0x4800);
    }

    #[test]
    fn filmic_is_monotonic_and_the_shoulder_compresses() {
        assert_eq!(filmic_tonemap(0.0, 0.22), 0.0);
        assert!((filmic_tonemap(1.0, Tonemap::DEFAULT_SHOULDER) - 0.4625).abs() < 1.0e-3);
        assert!((filmic_tonemap(4.0, Tonemap::DEFAULT_SHOULDER) - 0.8401).abs() < 1.0e-3);
        assert!(filmic_tonemap(Tonemap::WHITE, 0.22) > 0.999);
        let mut previous = -1.0;
        for step in 0..=400 {
            let x = step as f32 / 100.0;
            let y = filmic_tonemap(x, 0.22);
            assert!(y + 1.0e-5 >= previous, "{x} -> {y} after {previous}");
            previous = y;
        }
        let mid = filmic_tonemap(1.0, 0.22);
        assert!(mid < 0.95, "input 1 was clipped to {mid}");
        assert!(filmic_tonemap(1.5, 0.22) > mid);
        assert!(filmic_tonemap(4.0, 0.22) / 4.0 < mid);
        assert!((filmic_tonemap(4.0, 0.5) - filmic_tonemap(4.0, 0.22)).abs() > 0.02);
    }

    #[test]
    fn all_passes_off_match_the_stage() {
        let exporter = exporter();
        let mut pixels = vec![[0.0; 4]; 32 * 32];
        for y in 0..32 {
            for x in 0..32 {
                pixels[(y * 32 + x) as usize] = if x < 16 {
                    [1.0, 0.0, 0.0, 1.0]
                } else {
                    [0.0, 0.0, 1.0, 1.0]
                };
            }
        }
        let source = upload(&exporter, 32, 32, &pixels);
        let camera = ortho(5.0);
        let shot = shoot(
            &exporter,
            32,
            &camera,
            &[placed(0.0, Vec3::splat(2.05), &source)],
        );
        let stage_image = shot.stage.read(&exporter, &shot.frame).expect("stage");
        let mut chain = PostChain::new(32, 32).unwrap();
        let (image, _) = run(&mut chain, &exporter, &shot, &camera, 0);
        let again = chain
            .apply(&exporter, &shot.frame, &shot.depth, &camera, 0)
            .expect("reuse");
        assert_eq!(image.width, 32);
        let delta = max_channel_delta(&image, &stage_image).expect("size");
        assert!(
            delta <= DEFAULT_CHANNEL_TOLERANCE,
            "identity differed by {delta}, tolerance {DEFAULT_CHANNEL_TOLERANCE}"
        );
        assert_eq!(again.format, wgpu::TextureFormat::Rgba16Float);
        assert_eq!(again.width, 32);
    }

    #[test]
    fn focused_edge_stays_sharp_and_defocus_grows() {
        let exporter = exporter();
        let mut pixels = vec![[0.0, 0.0, 0.0, 1.0]; 64 * 64];
        for y in 0..64 {
            for x in 32..64 {
                pixels[(y * 64 + x) as usize] = [1.0, 1.0, 1.0, 1.0];
            }
        }
        let source = upload(&exporter, 64, 64, &pixels);
        let camera = ortho(5.0);
        let depth = camera.linear_depth(Vec3::ZERO);
        let shot = shoot(
            &exporter,
            64,
            &camera,
            &[placed(0.0, Vec3::splat(2.05), &source)],
        );
        let stage_color = {
            // Read the colour through an all-off chain so the width is in linear light.
            let mut plain = PostChain::new(64, 64).unwrap();
            run(&mut plain, &exporter, &shot, &camera, 0).1
        };
        let sharp_width = transition_width(&stage_color);
        let focused = camera.with_lens(lens(depth, 1.0));
        let mut chain = PostChain::new(64, 64).unwrap().with_config(PostConfig {
            dof: Some(DepthOfField {
                taps: DepthOfField::DEFAULT_TAPS,
                half_resolution: false,
            }),
            ..PostConfig::default()
        });
        assert_eq!(DepthOfField::DEFAULT_TAPS, 256);
        let focused_image = run(&mut chain, &exporter, &shot, &focused, 0).1;
        let focused_width = transition_width(&focused_image);
        assert!(
            focused_width <= sharp_width + 1,
            "in-focus width {focused_width}, stage {sharp_width}"
        );
        let focus = depth * 0.55;
        let medium_cam = camera.with_lens(lens(focus, 1.5));
        let wide_cam = camera.with_lens(lens(focus, 0.55));
        let medium_coc = medium_cam.circle_of_confusion(depth, 64.0);
        let wide_coc = wide_cam.circle_of_confusion(depth, 64.0);
        assert!(medium_coc > 4.0, "medium coc {medium_coc}");
        assert!(
            wide_coc > medium_coc + 4.0,
            "wide {wide_coc} medium {medium_coc}"
        );
        chain.set_config(PostConfig {
            dof: Some(DepthOfField {
                taps: 48,
                half_resolution: false,
            }),
            ..PostConfig::default()
        });
        let medium = transition_width(&run(&mut chain, &exporter, &shot, &medium_cam, 0).1);
        let wide = transition_width(&run(&mut chain, &exporter, &shot, &wide_cam, 0).1);
        assert!(
            medium > focused_width + 1,
            "defocus {medium} did not grow past {focused_width} (coc {medium_coc})"
        );
        assert!(
            wide > medium,
            "wider coc {wide_coc} width {wide} did not exceed {medium}"
        );
    }

    #[test]
    fn foreground_rejects_background_bleed() {
        let exporter = exporter();
        let red = upload(&exporter, 4, 4, &[[1.0, 0.0, 0.0, 1.0]; 16]);
        let green = upload(&exporter, 4, 4, &[[0.0, 1.0, 0.0, 1.0]; 16]);
        let camera = ortho(6.0);
        let shot = shoot(
            &exporter,
            64,
            &camera,
            &[
                placed(-1.5, Vec3::splat(2.4), &green),
                placed(1.0, Vec3::new(1.0, 2.2, 1.0), &red),
            ],
        );
        let fg = camera.linear_depth(Vec3::new(0.0, 0.0, 1.0));
        let view = camera.with_lens(lens(fg * 0.72, 0.8));
        let coc = view.circle_of_confusion(fg, 64.0);
        assert!(coc > 6.0, "foreground coc {coc} depth {fg}");
        let mut plain = PostChain::new(64, 64).unwrap();
        let stage = run(&mut plain, &exporter, &shot, &camera, 0).1;
        let mut chain = PostChain::new(64, 64).unwrap().with_config(PostConfig {
            dof: Some(DepthOfField {
                taps: 64,
                half_resolution: false,
            }),
            ..PostConfig::default()
        });
        let blurred = run(&mut chain, &exporter, &shot, &view, 0).1;
        let mut checked = false;
        let reach = coc.round() as i32;
        for y in 2..62 {
            for x in 2..62 {
                let pixel = at(&stage, x, y);
                if pixel[0] < 0.8 || pixel[1] > 0.08 {
                    continue;
                }
                let mut nearest = 99;
                for dy in -reach..=reach {
                    for dx in -reach..=reach {
                        let sx = x as i32 + dx;
                        let sy = y as i32 + dy;
                        if sx < 0 || sy < 0 || sx >= 64 || sy >= 64 {
                            continue;
                        }
                        let other = at(&stage, sx as u32, sy as u32);
                        if other[1] > 0.8 && other[0] < 0.08 {
                            nearest = nearest.min(dx.abs().max(dy.abs()));
                        }
                    }
                }
                if !(2..=reach).contains(&nearest) {
                    continue;
                }
                let out = at(&blurred, x, y);
                assert!(
                    out[1] < 0.12 && out[0] > 0.6,
                    "foreground {x},{y} picked up background {out:?}, coc {coc}"
                );
                checked = true;
                break;
            }
            if checked {
                break;
            }
        }
        assert!(
            checked,
            "no in-focus foreground pixel within the gather of the background"
        );
    }

    #[test]
    fn bloom_below_threshold_is_unchanged_and_a_spot_spreads() {
        let exporter = exporter();
        let camera = ortho(4.0);
        let dim = upload(&exporter, 32, 32, &[[0.25, 0.25, 0.25, 1.0]; 32 * 32]);
        let dim_shot = shoot(
            &exporter,
            32,
            &camera,
            &[placed(0.0, Vec3::splat(2.05), &dim)],
        );
        let mut chain = PostChain::new(32, 32).unwrap().with_config(PostConfig {
            bloom: Some(Bloom {
                threshold: 1.0,
                knee: 0.1,
                intensity: 0.5,
                radius: 1.0,
                levels: 4,
            }),
            ..PostConfig::default()
        });
        let (dim_out, _) = run(&mut chain, &exporter, &dim_shot, &camera, 0);
        let stage = dim_shot
            .stage
            .read(&exporter, &dim_shot.frame)
            .expect("stage");
        let delta = max_channel_delta(&dim_out, &stage).expect("size");
        assert!(
            delta <= DEFAULT_CHANNEL_TOLERANCE,
            "dim frame changed by {delta}"
        );

        let mut bright = vec![[0.0, 0.0, 0.0, 1.0]; 32 * 32];
        bright[(16 * 32 + 16) as usize] = [8.0, 8.0, 8.0, 1.0];
        let spot = upload(&exporter, 32, 32, &bright);
        let spot_shot = shoot(
            &exporter,
            32,
            &camera,
            &[placed(0.0, Vec3::splat(2.05), &spot)],
        );
        let before = {
            let mut plain = PostChain::new(32, 32).unwrap();
            run(&mut plain, &exporter, &spot_shot, &camera, 0).1
        };
        let first = chain
            .apply(&exporter, &spot_shot.frame, &spot_shot.depth, &camera, 0)
            .expect("bloom");
        let after_tex = first.texture.clone();
        let after = chain.read_linear(&exporter, &first).expect("linear");
        let reused = chain
            .apply(&exporter, &spot_shot.frame, &spot_shot.depth, &camera, 1)
            .expect("reuse");
        assert_eq!(after_tex, reused.texture, "bloom output was reallocated");
        let mut lit = 0;
        let mut sum_in = 0.0f32;
        let mut sum_out = 0.0f32;
        let mut max_in = 0.0f32;
        let mut max_out = 0.0f32;
        for y in 0..32 {
            for x in 0..32 {
                let inn = luma(at(&before, x, y));
                let out = luma(at(&after, x, y));
                assert!(out.is_finite(), "{x},{y} {out}");
                sum_in += inn;
                sum_out += out;
                max_in = max_in.max(inn);
                max_out = max_out.max(out);
                if inn < 0.05 && out > 0.05 {
                    lit += 1;
                }
            }
        }
        assert!(lit > 4, "bright spot lit {lit} new pixels");
        assert!(
            sum_out < sum_in * 12.0 + 1.0,
            "sum {sum_out} escaped {sum_in}"
        );
        assert!(
            max_out < max_in * 8.0 + 1.0,
            "max {max_out} escaped {max_in}"
        );
    }

    #[test]
    fn tonemap_shader_matches_the_curve() {
        let exporter = exporter();
        let values = [0.0, 0.25, 0.5, 1.0, 2.0, 4.0, 4.0, 4.0];
        let pixels: Vec<[f32; 4]> = values.iter().map(|v| [*v, *v, *v, 1.0]).collect();
        let source = upload(&exporter, 8, 1, &pixels);
        let camera = ortho(3.0);
        let mut stage = Stage::new(8, 1).unwrap().with_samples(1);
        let frame = stage
            .project(
                &exporter,
                &camera,
                &[placed(0.0, Vec3::splat(2.05), &source)],
            )
            .expect("project");
        let depth = stage.linear_depth().expect("depth");
        let shot = Shot {
            stage,
            frame,
            depth,
        };
        let mut chain = PostChain::new(8, 1).unwrap().with_config(PostConfig {
            tonemap: Some(Tonemap::new()),
            ..PostConfig::default()
        });
        let image = run(&mut chain, &exporter, &shot, &camera, 0).1;
        let mut previous = -1.0;
        for (x, input) in values.iter().enumerate() {
            let pixel = at(&image, x as u32, 0);
            let expected = filmic_tonemap(*input, Tonemap::DEFAULT_SHOULDER);
            assert!(
                (pixel[0] - expected).abs() < 0.03,
                "x {x} got {} expected {expected}",
                pixel[0]
            );
            assert!(pixel[0] + 1.0e-4 >= previous, "not monotonic at {x}");
            previous = pixel[0];
        }
        let at_one = at(&image, 3, 0)[0];
        assert!(at_one < 0.95, "input 1 clipped to {at_one}");
        assert!(at(&image, 5, 0)[0] > at_one);
        assert!(at(&image, 5, 0)[0] / 4.0 < at_one);
    }

    #[test]
    fn grain_is_deterministic() {
        let exporter = exporter();
        let gray = upload(&exporter, 16, 16, &[[0.5, 0.5, 0.5, 1.0]; 16 * 16]);
        let camera = ortho(4.0);
        let shot = shoot(
            &exporter,
            16,
            &camera,
            &[placed(0.0, Vec3::splat(2.05), &gray)],
        );
        let mut tone = Tonemap::new();
        tone.grain = 0.5;
        tone.seed = 11;
        let mut chain = PostChain::new(16, 16).unwrap().with_config(PostConfig {
            tonemap: Some(tone.clone()),
            ..PostConfig::default()
        });
        let first = run(&mut chain, &exporter, &shot, &camera, 4).0;
        let repeat = run(&mut chain, &exporter, &shot, &camera, 4).0;
        assert_eq!(first.rgba, repeat.rgba, "same index and seed changed");
        let other = run(&mut chain, &exporter, &shot, &camera, 5).0;
        assert_ne!(first.rgba, other.rgba, "a later frame matched");
        tone.seed = 12;
        chain.set_config(PostConfig {
            tonemap: Some(tone),
            ..PostConfig::default()
        });
        let seeded = run(&mut chain, &exporter, &shot, &camera, 4).0;
        assert_ne!(first.rgba, seeded.rgba, "a different seed matched");
    }

    #[test]
    fn a_translucent_edge_stays_premultiplied() {
        let exporter = exporter();
        let red = upload(&exporter, 4, 4, &[[0.5, 0.0, 0.0, 0.5]; 16]);
        let camera = ortho(4.0);
        let depth = camera.linear_depth(Vec3::ZERO);
        let shot = shoot(
            &exporter,
            16,
            &camera,
            &[placed(0.0, Vec3::splat(2.05), &red)],
        );
        let mut chain = PostChain::new(16, 16).unwrap().with_config(PostConfig {
            dof: Some(DepthOfField {
                taps: 16,
                half_resolution: false,
            }),
            bloom: Some(Bloom {
                threshold: 4.0,
                knee: 0.0,
                intensity: 1.0,
                radius: 1.0,
                levels: 3,
            }),
            subpixel: Some(SubpixelMask {
                pattern: SubpixelPattern::Stripe,
                strength: 1.0,
                pitch: 64.0,
            }),
            tonemap: Some(Tonemap::new()),
        });
        let view = camera.with_lens(lens(depth, 2.0));
        let image = run(&mut chain, &exporter, &shot, &view, 0).1;
        let pixel = at(&image, 8, 8);
        let expected = filmic_tonemap(3.0, Tonemap::DEFAULT_SHOULDER) * 0.5;
        assert!((pixel[3] - 0.5).abs() < 0.04, "coverage changed: {pixel:?}");
        assert!(
            (pixel[0] - expected).abs() < 0.06,
            "straight red was not preserved: {pixel:?} expected about {expected}"
        );
        assert!(pixel[1] < 0.03 && pixel[2] < 0.03, "fringe {pixel:?}");
    }

    #[test]
    fn targets_are_reused_and_bad_sizes_fail() {
        assert!(matches!(PostChain::new(0, 8), Err(ExportError::Empty)));
        assert!(matches!(
            PostChain::new(9000, 16),
            Err(ExportError::TooLarge {
                width: 9000,
                height: 16
            })
        ));
        let exporter = exporter();
        let source = upload(&exporter, 8, 8, &[[0.2, 0.3, 0.4, 1.0]; 64]);
        let camera = ortho(3.0);
        let shot = shoot(
            &exporter,
            16,
            &camera,
            &[placed(0.0, Vec3::splat(2.05), &source)],
        );
        let mut chain = PostChain::new(16, 16).unwrap().with_config(PostConfig {
            bloom: Some(Bloom {
                levels: 2,
                ..Bloom::new()
            }),
            ..PostConfig::default()
        });
        let first = chain
            .apply(&exporter, &shot.frame, &shot.depth, &camera, 0)
            .expect("apply");
        let scratch = chain.gpu.as_ref().unwrap().scratch[0].texture.clone();
        let bloom = chain.gpu.as_ref().unwrap().bloom.as_ref().unwrap().levels[0]
            .down
            .texture
            .clone();
        let second = chain
            .apply(&exporter, &shot.frame, &shot.depth, &camera, 1)
            .expect("reuse");
        assert_eq!(first.texture, second.texture);
        assert_eq!(scratch, chain.gpu.as_ref().unwrap().scratch[0].texture);
        assert_eq!(
            bloom,
            chain.gpu.as_ref().unwrap().bloom.as_ref().unwrap().levels[0]
                .down
                .texture
        );
        let small = shoot(
            &exporter,
            8,
            &camera,
            &[placed(0.0, Vec3::splat(2.05), &source)],
        );
        let err = chain
            .apply(&exporter, &small.frame, &small.depth, &camera, 2)
            .expect_err("size");
        assert!(matches!(
            err,
            ExportError::Mismatch {
                expected_width: 16,
                expected_height: 16,
                width: 8,
                height: 8
            }
        ));
        assert_eq!(scratch, chain.gpu.as_ref().unwrap().scratch[0].texture);
        chain.set_config(PostConfig {
            bloom: Some(Bloom {
                levels: 4,
                ..Bloom::new()
            }),
            dof: Some(DepthOfField {
                taps: 8,
                half_resolution: true,
            }),
            ..PostConfig::default()
        });
        let _ = chain
            .apply(&exporter, &shot.frame, &shot.depth, &camera, 3)
            .expect("rebuild");
        assert_eq!(scratch, chain.gpu.as_ref().unwrap().scratch[0].texture);
        assert_ne!(
            bloom,
            chain.gpu.as_ref().unwrap().bloom.as_ref().unwrap().levels[0]
                .down
                .texture
        );
        let half = chain
            .gpu
            .as_ref()
            .unwrap()
            .half
            .as_ref()
            .unwrap()
            .texture
            .clone();
        let _ = chain
            .apply(&exporter, &shot.frame, &shot.depth, &camera, 4)
            .expect("half reuse");
        assert_eq!(
            half,
            chain.gpu.as_ref().unwrap().half.as_ref().unwrap().texture
        );
    }
}
