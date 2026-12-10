//! A projected surface as an entity in the existing world.
//!
//! The world, its components, and its hierarchy live in [`rndr_core`]. The
//! stage and the post chain live here, and this crate already depends on
//! `rndr_core`, so the node stays in `rndr_render` behind `capture`. Putting
//! it in `rndr_core` would make the core depend on the renderer. The private
//! `surface` module is the video-frame uploader, which is a different job.
//!
//! [`crate::projected::ProjectedSurface`] on an entity names that entity's
//! subtree as the source. [`crate::projected::draw_surface`] paints the
//! subtree, draws it through [`crate::stage::Stage::project`], then
//! [`crate::post::PostChain`].
//! [`crate::sequence::FrameSequence::render_surface`] does that once per
//! presented frame. The stage and the chain are kept on
//! [`crate::projected::SurfaceTargets`] and replaced only when the output
//! size changes. Removing the component, or despawning the entity, drops
//! that slot on the next call.
//!
//! Colour stays premultiplied linear `Rgba16Float` until the sRGB readback.
//! [`crate::DEFAULT_CHANNEL_TOLERANCE`] is the usual comparison limit and is
//! not hard-coded into the node.

use std::collections::HashMap;

use glam::Mat4;
use rndr_core::{App, Entity, World};
use rndr_paint::Frame;

use crate::export::ExportError;
use crate::post::{PostChain, PostConfig};
use crate::sequence::SequenceError;
use crate::stage::{Camera, ProjectedQuad, Stage};
use crate::{FrameFormat, FrameTexture};

/// One projected subtree.
///
/// `width` and `height` are the stage, in pixels. `scale` is capture pixels
/// per logical point and must match the [`crate::sequence::FrameSequence`]
/// scale. The subtree is painted in viewport coordinates, so lay it out to
/// fill that logical size. `model` places the unit quad (x and y from −0.5
/// to 0.5). `post` is the optional chain; `None` copies the stage through.
#[derive(Clone, Debug)]
pub struct ProjectedSurface {
    /// Stage width in pixels.
    pub width: u32,
    /// Stage height in pixels.
    pub height: u32,
    /// Capture pixels per logical point.
    pub scale: f32,
    /// View, projection, and lens.
    pub camera: Camera,
    /// Quad placement. The mesh is the unit square on z = 0.
    pub model: Mat4,
    /// Post chain. `None` leaves the projected colour unchanged.
    pub post: Option<PostConfig>,
}

impl rndr_core::Component for ProjectedSurface {}

impl ProjectedSurface {
    /// A `width` by `height` stage at scale 1, identity placement, no post.
    pub fn new(width: u32, height: u32, camera: Camera) -> Self {
        Self {
            width,
            height,
            scale: 1.0,
            camera,
            model: Mat4::IDENTITY,
            post: None,
        }
    }

    /// Capture pixels per logical point.
    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// Replace the quad placement.
    pub fn with_model(mut self, model: Mat4) -> Self {
        self.model = model;
        self
    }

    /// Replace the post chain. `None` skips every pass.
    pub fn with_post(mut self, post: Option<PostConfig>) -> Self {
        self.post = post;
        self
    }

    /// Pixel size of the offscreen subtree capture.
    pub fn capture_size(&self) -> Result<(u32, u32), SequenceError> {
        if !self.scale.is_finite() || self.scale <= 0.0 {
            return Err(SequenceError::InvalidScale);
        }
        let width = (self.width as f32 * self.scale).round();
        let height = (self.height as f32 * self.scale).round();
        if !width.is_finite() || !height.is_finite() || width < 1.0 || height < 1.0 {
            return Err(SequenceError::Size(ExportError::Empty));
        }
        if width > u32::MAX as f32 || height > u32::MAX as f32 {
            return Err(SequenceError::Size(ExportError::TooLarge {
                width: self.width,
                height: self.height,
            }));
        }
        Ok((width as u32, height as u32))
    }
}

/// Installs [`SurfaceTargets`]. Optional: [`draw_surface`] inserts it when
/// it is missing.
pub struct ProjectedSurfacePlugin;

impl rndr_core::Plugin for ProjectedSurfacePlugin {
    fn build(self, app: &mut App) {
        if app.world().resource::<SurfaceTargets>().is_none() {
            app.world_mut().insert_resource(SurfaceTargets::default());
        }
    }
}

struct Slot {
    width: u32,
    height: u32,
    stage: Stage,
    post: PostChain,
    color: Option<wgpu::Texture>,
}

/// Stage and post chain for each live [`ProjectedSurface`], keyed by entity.
///
/// A slot stays while the entity and the component do, and while the output
/// size stays the same. [`Self::color_target`] is the resolved stage colour
/// from the last successful draw.
#[derive(Default)]
pub struct SurfaceTargets {
    slots: HashMap<Entity, Slot>,
}

impl SurfaceTargets {
    /// How many stage/post pairs are still held.
    pub fn retained(&self) -> usize {
        self.slots.len()
    }

    /// Resolved stage colour from the last draw of `entity`, if it has one.
    pub fn color_target(&self, entity: Entity) -> Option<wgpu::Texture> {
        self.slots.get(&entity).and_then(|slot| slot.color.clone())
    }

    fn retain(&mut self, live: &[Entity]) {
        self.slots.retain(|entity, _| live.contains(entity));
    }

    fn ensure(&mut self, entity: Entity, width: u32, height: u32) -> Result<(), SequenceError> {
        if let Some(slot) = self.slots.get(&entity) {
            if slot.width == width && slot.height == height {
                return Ok(());
            }
        }
        self.slots.insert(
            entity,
            Slot {
                width,
                height,
                stage: Stage::new(width, height).map_err(SequenceError::Size)?,
                post: PostChain::new(width, height).map_err(SequenceError::Size)?,
                color: None,
            },
        );
        Ok(())
    }
}

/// Paint the live [`ProjectedSurface`] and read it back to 8-bit sRGB.
///
/// `sequence` is `(width, height, scale)` of the frame sequence. When it is
/// set, the surface's capture size and scale must match, because the subtree
/// was laid out in that viewport. `None` skips that check.
///
/// The chosen entity is the live surface with the lowest entity index. Other
/// surfaces are not drawn, and their slots are dropped. No live surface drops
/// every slot and returns [`SequenceError::NoSurface`].
pub fn draw_surface(
    app: &mut App,
    exporter: &mut crate::Exporter,
    frame_index: u64,
    sequence: Option<(u32, u32, f32)>,
) -> Result<crate::RgbaImage, SequenceError> {
    if app.world().resource::<SurfaceTargets>().is_none() {
        app.world_mut().insert_resource(SurfaceTargets::default());
    }
    let live = app.world().entities_with::<ProjectedSurface>();
    let entity = live
        .iter()
        .copied()
        .min_by_key(|id| (id.index(), id.generation()));
    {
        let targets = app
            .world_mut()
            .resource_mut::<SurfaceTargets>()
            .expect("surface targets");
        targets.retain(&live);
    }
    let Some(entity) = entity else {
        return Err(SequenceError::NoSurface);
    };
    let spec = app
        .world()
        .get::<ProjectedSurface>(entity)
        .expect("surface")
        .clone();
    let (tex_w, tex_h) = spec.capture_size()?;
    if let Some((width, height, scale)) = sequence {
        if (scale - spec.scale).abs() > f32::EPSILON || !scale.is_finite() {
            return Err(SequenceError::InvalidScale);
        }
        if width != tex_w || height != tex_h {
            return Err(SequenceError::Export(ExportError::Mismatch {
                expected_width: width,
                expected_height: height,
                width: tex_w,
                height: tex_h,
            }));
        }
    }
    {
        let targets = app
            .world_mut()
            .resource_mut::<SurfaceTargets>()
            .expect("surface targets");
        targets.ensure(entity, spec.width, spec.height)?;
        let slot = targets.slots.get_mut(&entity).expect("slot");
        slot.post.set_config(spec.post.clone().unwrap_or_default());
    }
    let (quads, draws) = rndr_paint::paint_subtree(app.world(), entity);
    let painted = Frame {
        quads,
        draws,
        slots: Vec::new(),
    };
    let texture = exporter
        .render_frame_texture(
            Some(app.world()),
            &painted,
            tex_w,
            tex_h,
            spec.scale,
            FrameFormat::Linear16,
        )
        .map_err(SequenceError::Export)?;
    project_read(
        app.world_mut(),
        exporter,
        entity,
        &spec,
        &texture,
        frame_index,
    )
}

fn project_read(
    world: &mut World,
    exporter: &mut crate::Exporter,
    entity: Entity,
    spec: &ProjectedSurface,
    texture: &FrameTexture,
    frame_index: u64,
) -> Result<crate::RgbaImage, SequenceError> {
    let targets = world
        .resource_mut::<SurfaceTargets>()
        .expect("surface targets");
    let slot = targets.slots.get_mut(&entity).expect("slot");
    let quad = ProjectedQuad::from_frame(spec.model, texture);
    let frame = slot
        .stage
        .project(exporter, &spec.camera, &[quad])
        .map_err(SequenceError::Export)?;
    let depth = slot
        .stage
        .linear_depth()
        .ok_or(SequenceError::Export(ExportError::Device))?;
    let output = slot
        .post
        .apply(exporter, &frame, &depth, &spec.camera, frame_index)
        .map_err(SequenceError::Export)?;
    slot.color = Some(frame.texture.clone());
    slot.post
        .read(exporter, &output)
        .map_err(SequenceError::Export)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::post::{DepthOfField, Tonemap};
    use crate::sequence::{CaptureApp, FrameSequence, FrameSink};
    use crate::stage::Lens;
    use crate::{max_channel_delta, Exporter, DEFAULT_CHANNEL_TOLERANCE};
    use glam::Vec3;
    use rndr_core::{Color, Layout, Size};
    use rndr_paint::paint_subtree;
    use std::time::Duration;

    fn exporter() -> Exporter {
        Exporter::new().expect("graphics adapter")
    }

    fn camera() -> Camera {
        Camera::new(
            Camera::orthographic(-1.0, 1.0, -1.0, 1.0, 0.1, 20.0),
            Camera::look_at(Vec3::new(0.0, 0.0, 2.0), Vec3::ZERO, Vec3::Y),
        )
    }

    fn cover() -> Mat4 {
        Mat4::from_scale(Vec3::new(2.0, 2.0, 1.0))
    }

    fn app() -> CaptureApp {
        CaptureApp::new(64, 64, 1.0).expect("viewport")
    }

    fn surface_on(capture: &mut CaptureApp, color: Color) -> Entity {
        capture.app.world_mut().spawn((
            Layout {
                width: Size::Px(64.0),
                height: Size::Px(64.0),
                ..Layout::column()
            },
            color,
            ProjectedSurface::new(64, 64, camera()).with_model(cover()),
        ))
    }

    fn manual(capture: &mut CaptureApp, gpu: &mut Exporter, entity: Entity) -> crate::RgbaImage {
        capture.app.update();
        let spec = capture
            .app
            .world()
            .get::<ProjectedSurface>(entity)
            .unwrap()
            .clone();
        let (quads, draws) = paint_subtree(capture.app.world(), entity);
        let painted = Frame {
            quads,
            draws,
            slots: Vec::new(),
        };
        let (tex_w, tex_h) = spec.capture_size().unwrap();
        let texture = gpu
            .render_frame_texture(
                Some(capture.app.world()),
                &painted,
                tex_w,
                tex_h,
                spec.scale,
                FrameFormat::Linear16,
            )
            .unwrap();
        let mut stage = Stage::new(spec.width, spec.height).unwrap();
        let mut post = PostChain::new(spec.width, spec.height)
            .unwrap()
            .with_config(spec.post.clone().unwrap_or_default());
        let frame = stage
            .project(
                gpu,
                &spec.camera,
                &[ProjectedQuad::from_frame(spec.model, &texture)],
            )
            .unwrap();
        let depth = stage.linear_depth().unwrap();
        let output = post.apply(gpu, &frame, &depth, &spec.camera, 0).unwrap();
        post.read(gpu, &output).unwrap()
    }

    fn pixel(image: &crate::RgbaImage, x: u32, y: u32) -> [u8; 4] {
        let index = ((y * image.width + x) * 4) as usize;
        [
            image.rgba[index],
            image.rgba[index + 1],
            image.rgba[index + 2],
            image.rgba[index + 3],
        ]
    }

    fn srgb8(linear: f32) -> u8 {
        let encoded = if linear <= 0.0031308 {
            12.92 * linear
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        };
        (encoded * 255.0).round().clamp(0.0, 255.0) as u8
    }

    #[test]
    fn ecs_matches_the_manual_stage_and_post_chain() {
        let mut capture = app();
        let entity = surface_on(&mut capture, Color::rgb(0.8, 0.1, 0.1));
        let mut gpu = exporter();
        let manual = manual(&mut capture, &mut gpu, entity);
        let ecs = draw_surface(&mut capture.app, &mut gpu, 0, None).unwrap();
        let delta = max_channel_delta(&manual, &ecs).unwrap();
        assert!(
            delta <= DEFAULT_CHANNEL_TOLERANCE,
            "ecs differed from manual by {delta}, tolerance {DEFAULT_CHANNEL_TOLERANCE}"
        );
        let center = pixel(&ecs, 32, 32);
        assert!(center[0] > 200 && center[3] == 255, "center {center:?}");
    }

    fn split_scene(capture: &mut CaptureApp) {
        let root = capture.app.world_mut().spawn((
            Layout {
                width: Size::Px(64.0),
                height: Size::Px(64.0),
                ..Layout::row()
            },
            ProjectedSurface::new(64, 64, camera()).with_model(cover()),
        ));
        let left = capture.app.world_mut().spawn((
            Layout {
                width: Size::Px(32.0),
                height: Size::Px(64.0),
                ..Layout::column()
            },
            Color::rgb(0.85, 0.1, 0.1),
        ));
        let right = capture.app.world_mut().spawn((
            Layout {
                width: Size::Px(32.0),
                height: Size::Px(64.0),
                ..Layout::column()
            },
            Color::rgb(0.1, 0.2, 0.85),
        ));
        rndr_core::set_parent(capture.app.world_mut(), left, root);
        rndr_core::set_parent(capture.app.world_mut(), right, root);
    }

    fn script(index: u64, capture: &mut CaptureApp) {
        let entity = capture.app.world().entities_with::<ProjectedSurface>()[0];
        let surface = capture
            .app
            .world_mut()
            .get_mut::<ProjectedSurface>(entity)
            .unwrap();
        surface.post = Some(PostConfig {
            dof: Some(DepthOfField {
                taps: 24,
                half_resolution: false,
            }),
            ..PostConfig::default()
        });
        surface.camera = camera().with_lens(Lens {
            focus: 2.0,
            aperture: 1.2,
            focal_length: 1.0,
            fov_y: 1.0,
        });
        if index == 1 {
            surface.model = Mat4::from_translation(Vec3::new(4.0, 0.0, 0.0)) * cover();
        }
        if index == 2 {
            surface.model = cover();
            surface.camera = camera().with_lens(Lens {
                focus: 0.7,
                aperture: 0.8,
                focal_length: 1.0,
                fov_y: 1.0,
            });
        }
        if index == 3 {
            surface.camera = camera().with_lens(Lens {
                focus: 2.0,
                aperture: 1.2,
                focal_length: 1.0,
                fov_y: 1.0,
            });
            surface.post = Some(PostConfig {
                tonemap: Some(Tonemap {
                    exposure: 0.0,
                    ..Tonemap::new()
                }),
                ..PostConfig::default()
            });
        }
    }

    #[test]
    fn component_edits_apply_on_the_next_frame_and_repeat() {
        let mut gpu = exporter();
        let mut run = || {
            let mut capture = app();
            split_scene(&mut capture);
            let mut frames = Vec::new();
            for index in 0..4 {
                capture.app.update();
                script(index, &mut capture);
                frames.push(draw_surface(&mut capture.app, &mut gpu, index, None).unwrap());
            }
            frames
        };
        let first = run();
        let second = run();
        assert_eq!(first.len(), 4);
        for (left, right) in first.iter().zip(&second) {
            assert_eq!(left.rgba, right.rgba);
        }
        assert_ne!(
            first[0].rgba, first[1].rgba,
            "transform did not move the quad"
        );
        assert_ne!(
            first[0].rgba, first[2].rgba,
            "focus did not change the frame"
        );
        assert_ne!(
            first[2].rgba, first[3].rgba,
            "post toggle did not change the frame"
        );
    }

    #[test]
    fn targets_are_reused_until_resize_or_removal() {
        let mut capture = app();
        let entity = surface_on(&mut capture, Color::rgb(0.2, 0.6, 0.3));
        let mut gpu = exporter();
        capture.app.update();
        let _ = draw_surface(&mut capture.app, &mut gpu, 0, None).unwrap();
        let first = capture
            .app
            .world()
            .resource::<SurfaceTargets>()
            .unwrap()
            .color_target(entity)
            .unwrap();
        let _ = draw_surface(&mut capture.app, &mut gpu, 1, None).unwrap();
        let again = capture
            .app
            .world()
            .resource::<SurfaceTargets>()
            .unwrap()
            .color_target(entity)
            .unwrap();
        assert_eq!(first, again, "stage colour was reallocated");
        assert_eq!(
            capture
                .app
                .world()
                .resource::<SurfaceTargets>()
                .unwrap()
                .retained(),
            1
        );
        {
            let surface = capture
                .app
                .world_mut()
                .get_mut::<ProjectedSurface>(entity)
                .unwrap();
            surface.width = 48;
            surface.height = 40;
        }
        let resized = draw_surface(&mut capture.app, &mut gpu, 2, None).unwrap();
        assert_eq!((resized.width, resized.height), (48, 40));
        let replaced = capture
            .app
            .world()
            .resource::<SurfaceTargets>()
            .unwrap()
            .color_target(entity)
            .unwrap();
        assert_ne!(first, replaced, "resize kept the old stage");
        rndr_core::despawn(capture.app.world_mut(), entity);
        let err = draw_surface(&mut capture.app, &mut gpu, 3, None).unwrap_err();
        assert!(matches!(err, SequenceError::NoSurface));
        assert_eq!(
            capture
                .app
                .world()
                .resource::<SurfaceTargets>()
                .unwrap()
                .retained(),
            0
        );
    }

    #[test]
    fn a_translucent_edge_is_not_fringed() {
        let mut capture = app();
        let entity = surface_on(&mut capture, Color::rgba(1.0, 0.0, 0.0, 0.5));
        {
            let surface = capture
                .app
                .world_mut()
                .get_mut::<ProjectedSurface>(entity)
                .unwrap();
            surface.post = Some(PostConfig {
                dof: Some(DepthOfField {
                    taps: 8,
                    half_resolution: false,
                }),
                tonemap: Some(Tonemap::new()),
                ..PostConfig::default()
            });
            surface.camera = camera().with_lens(Lens {
                focus: 2.0,
                aperture: 8.0,
                focal_length: 1.0,
                fov_y: 1.0,
            });
        }
        let mut gpu = exporter();
        capture.app.update();
        let image = draw_surface(&mut capture.app, &mut gpu, 0, None).unwrap();
        let sample = pixel(&image, 32, 32);
        let expected = srgb8(crate::post::filmic_tonemap(1.0, Tonemap::DEFAULT_SHOULDER) * 0.5);
        let darkened = srgb8(crate::post::filmic_tonemap(0.5, Tonemap::DEFAULT_SHOULDER));
        assert!(
            sample[0].abs_diff(expected) <= DEFAULT_CHANNEL_TOLERANCE,
            "red {sample:?} expected about {expected}"
        );
        assert!(sample[1] <= DEFAULT_CHANNEL_TOLERANCE && sample[2] <= DEFAULT_CHANNEL_TOLERANCE);
        assert!(
            sample[3].abs_diff(128) <= DEFAULT_CHANNEL_TOLERANCE,
            "alpha {sample:?}"
        );
        assert!(
            sample[0].abs_diff(darkened) > DEFAULT_CHANNEL_TOLERANCE,
            "edge was tonemapped without restoring coverage: {sample:?}"
        );
    }

    #[derive(Default)]
    struct Mem(Vec<crate::RgbaImage>);

    impl FrameSink for Mem {
        fn write_frame(
            &mut self,
            _index: u64,
            _time: Duration,
            image: &crate::RgbaImage,
        ) -> Result<(), SequenceError> {
            self.0.push(image.clone());
            Ok(())
        }
    }

    #[test]
    fn render_surface_follows_the_sequence_clock() {
        let sequence = FrameSequence::new(24.0, 64, 64, 1.0)
            .unwrap()
            .with_max_substep(Duration::ZERO);
        let mut capture = app();
        surface_on(&mut capture, Color::rgb(0.3, 0.3, 0.8));
        let mut gpu = exporter();
        let mut sink = Mem::default();
        sequence
            .render_surface(&mut capture, &mut gpu, 2, &mut sink, |_, _, _| {})
            .unwrap();
        assert_eq!(sink.0.len(), 2);
        assert_eq!(sink.0[0].width, 64);
        assert_eq!(sink.0[0].rgba, sink.0[1].rgba);
    }
}
