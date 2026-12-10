//! Shared bounded analytical 2.5D optics. Applications provide geometry and an
//! application-owned snapshot; native input/layout/animation remain independent.
//! One effect composes at most 16 participants before deriving normals/transport.
//! Keep labels/focus as children of the EffectSlot, painted after optics.
use rndr_core::optical_material::OpticalMaterial;
use std::sync::{Arc, Mutex};
#[derive(Clone, Debug)]
/// Application-owned scene snapshot read once per draw. Mutations do not request frames.
pub struct OpticalScene {
    /// Actual effect draw/allocation counters.
    pub stats: OpticalResourceStats,
    /// Shared declarative material and lighting.
    pub material: OpticalMaterial,
    /// Compact smooth-union support, bounded to 0..=32 logical points.
    pub group_width: f32,
    /// Bounded 0..=1 entrance deformation from application-owned dynamics.
    pub pulse: f32,
    /// Render an opaque quiet material instead of optical transmission.
    pub opaque: bool,
    /// Per-participant visibility, independent of widget identity.
    pub visible: [bool; 16],
    /// Application-owned per-participant translations in logical points.
    pub offsets: [[f32; 2]; 16],
}
impl Default for OpticalScene {
    fn default() -> Self {
        Self {
            visible: [true; 16],
            stats: Default::default(),
            material: OpticalMaterial::default(),
            group_width: 0.,
            pulse: 0.,
            opaque: false,
            offsets: [[0.; 2]; 16],
        }
    }
}
/// Thread-safe application-owned snapshot shared with an optical GPU effect.
pub type SharedOpticalScene = Arc<Mutex<OpticalScene>>;

#[derive(Clone, Debug, Default)]
/// Cumulative actual effect resource/encode counters, not GPU durations.
pub struct OpticalResourceStats {
    /// Active effect invocations, not individual GPU draw calls.
    pub draws: u64,
    /// Pipeline sets actually created.
    pub pipelines_created: u64,
    /// Scratch textures actually created.
    pub scratch_created: u64,
    /// Draws reusing the existing scratch texture.
    pub scratch_reused: u64,
    /// Uniform buffers actually created.
    pub uniform_created: u64,
    /// Pixels inside the encoded horizontal-filter scissor.
    pub blur_pixels: u64,
}

use crate::{wgpu, EffectContext, GpuEffect};
use rndr_core::optical_material::RoundedGeometry;
use std::collections::HashMap;
struct Pipelines {
    glass: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}
struct Scratch {
    size: [u32; 2],
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
}
/// Reusable optical pass for up to 16 declarative rounded participants.
///
/// Slot data: [body strength, dark appearance (0/1), reserved, diagnostic mode].
/// Modes: negative disabled, 0 baseline blur, 1 optical, 2 index matched,
/// 3 independent interface bypass. Geometry is slot-local in logical points.
pub struct OpticalMaterialEffect {
    /// Snapshot owned and updated by the application, outside material scheduling.
    pub state: SharedOpticalScene,
    surfaces: Vec<RoundedGeometry>,
    gpu: OpticalGpu,
}

#[derive(Default)]
pub(crate) struct OpticalGpu {
    uniform: Option<wgpu::Buffer>,
    pipes: HashMap<(wgpu::TextureFormat, u32), Pipelines>,
    scratch: Option<Scratch>,
    /// This frame's point lights, in logical points and sRGB.
    lights: Vec<rndr_core::light::PointLight>,
}
// SAFETY: wgpu's WebGPU handles are `!Send` only because they hold `Rc`s;
// wasm32-unknown-unknown without atomics runs this on its single thread.
#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
unsafe impl Send for OpticalGpu {}
impl OpticalMaterialEffect {
    /// Create an effect with validated finite rounded-rectangle geometry.
    /// Panics for more than 16 participants or invalid bounds/radii.
    pub fn new(surfaces: Vec<RoundedGeometry>) -> Self {
        assert!(surfaces.len() <= 16 && surfaces.iter().all(|s| s.validate()));
        Self {
            state: Default::default(),
            surfaces,
            gpu: OpticalGpu::default(),
        }
    }
}
fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat, samples: u32) -> Pipelines {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("optical-material"),
        source: wgpu::ShaderSource::Wgsl(
            concat!(
                include_str!("optical_material/interface.wgsl"),
                "\n",
                include_str!("optical_material/bevel.wgsl"),
                "\n",
                include_str!("optical_material/glass.wgsl")
            )
            .into(),
        ),
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let make = |vertex, entry: &'static str, format, samples| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(entry),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some(vertex),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        })
    };
    Pipelines {
        glass: make("vs", "fs", format, samples),
        blur: make("vs_blur", "fs_blur", wgpu::TextureFormat::Rgba16Float, 1),
        layout,
        sampler: device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("glass-linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        }),
    }
}
impl GpuEffect for OpticalMaterialEffect {
    fn draw(&mut self, cx: &mut EffectContext<'_>) {
        if cx.backdrop().is_none() || cx.site.data[3] < 0.0 {
            return;
        }
        let state = self.state.lock().unwrap().clone();
        let material = state.material;
        assert!(material.validate());
        assert!(state.group_width.is_finite() && (0.0..=32.0).contains(&state.group_width));
        assert!(state.pulse.is_finite() && (0.0..=1.0).contains(&state.pulse));
        assert!(state
            .offsets
            .iter()
            .flatten()
            .all(|v| v.is_finite() && v.abs() <= 2048.));
        self.gpu.draw(
            cx,
            &state,
            &self.surfaces,
            None,
            &mut self.state.lock().unwrap().stats,
        );
    }
}

impl OpticalGpu {
    /// Point lights for the glass drawn this frame.
    pub(crate) fn set_lights(&mut self, lights: &[rndr_core::light::PointLight]) {
        self.lights.clear();
        self.lights
            .extend_from_slice(&lights[..lights.len().min(rndr_core::light::MAX_EMITTERS)]);
    }

    pub(crate) fn draw_material(
        &mut self,
        cx: &mut EffectContext<'_>,
        op: &rndr_paint::MaterialOp,
    ) {
        // Participants are slot-local: the site rect is the group's bounds.
        let origin = op.bounds();
        let surfaces: Vec<RoundedGeometry> = op
            .participants()
            .map(|g| {
                RoundedGeometry::new(
                    g.rect.x - origin.x,
                    g.rect.y - origin.y,
                    g.rect.w,
                    g.rect.h,
                    g.radius,
                )
                .with_smoothing(g.smoothing)
            })
            .collect();
        let state = OpticalScene {
            material: op.optics,
            group_width: op.blend.clamp(0., 32.),
            ..Default::default()
        };
        self.draw(
            cx,
            &state,
            &surfaces,
            Some(op.opacity),
            &mut OpticalResourceStats::default(),
        );
    }

    fn draw(
        &mut self,
        cx: &mut EffectContext<'_>,
        state: &OpticalScene,
        surfaces: &[RoundedGeometry],
        opacity: Option<f32>,
        stats: &mut OpticalResourceStats,
    ) {
        let site = cx.site;
        let Some(back) = cx.backdrop().cloned() else {
            return;
        };
        let material = state.material;
        // Node glass scatters by roughness × presence; nothing to scatter, no blur pass.
        let blur = opacity.is_none() || material.roughness * material.presence > 0.0;
        stats.draws += 1;
        if !self.pipes.contains_key(&(site.format, site.samples)) {
            stats.pipelines_created += 1;
        }
        if self.uniform.is_none() {
            stats.uniform_created += 1;
        }
        let p = self
            .pipes
            .entry((site.format, site.samples))
            .or_insert_with(|| pipeline(cx.device, site.format, site.samples));
        if blur && self.scratch.as_ref().is_none_or(|s| s.size != site.size) {
            stats.scratch_created += 1;
            let texture = cx.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("shared-glass-horizontal-blur"),
                size: wgpu::Extent3d {
                    width: site.size[0],
                    height: site.size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            self.scratch = Some(Scratch {
                size: site.size,
                _texture: texture,
                view,
            });
        } else if blur {
            stats.scratch_reused += 1;
        }
        let mut values = vec![
            site.rect[0],
            site.rect[1],
            site.rect[2],
            site.rect[3],
            site.size[0] as f32,
            site.size[1] as f32,
            site.scale,
            surfaces.len() as f32,
        ];
        // Node glass has no slot data; its slot carries the shape extras instead.
        values.extend(match opacity {
            Some(_) => [material.dome, material.dispersion, material.presence, 1.0],
            None => site.data,
        });
        values.extend([
            material.profile.width,
            material.profile.rise * (1.0 + state.pulse * 0.12),
            material.profile.thickness,
            state.group_width,
        ]);
        values.extend([
            material.ior,
            material.elevation,
            material.light.exposure,
            opacity.unwrap_or(-1.0),
        ]);
        values.extend([
            material.absorption[0],
            material.absorption[1],
            material.absorption[2],
            material.roughness,
        ]);
        values.extend([
            material.light.direction[0],
            material.light.direction[1],
            material.light.direction[2],
            if state.opaque { 1.0 } else { 0.0 },
        ]);
        for i in 0..16 {
            if let Some(s) = surfaces.get(i) {
                values.extend([
                    s.rect.x + state.offsets[i][0],
                    s.rect.y + state.offsets[i][1],
                    s.rect.w,
                    s.rect.h,
                    s.radius,
                    if state.visible[i] { 1.0 } else { 0.0 },
                    s.smoothing,
                    0.0,
                ]);
            } else {
                values.extend([0.0; 8]);
            }
        }
        // Point lights: centre, reach (logical points, like the shader's
        // `screen`) and strength, then
        // colour in the target's working space.
        let linear = |c: f32| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let srgb = crate::color::linear_working_space(site.format);
        for i in 0..rndr_core::light::MAX_EMITTERS {
            match self.lights.get(i) {
                Some(l) => {
                    let ch = |c: f32| {
                        let c = c.clamp(0.0, 1.0);
                        if srgb {
                            linear(c)
                        } else {
                            c
                        }
                    };
                    values.extend([
                        l.center[0],
                        l.center[1],
                        l.radius,
                        l.intensity,
                        ch(l.color.r),
                        ch(l.color.g),
                        ch(l.color.b),
                        1.0,
                    ]);
                }
                None => values.extend([0.0; 8]),
            }
        }
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let uniform = self.uniform.get_or_insert_with(|| {
            cx.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("optical-material-and-participants"),
                size: bytes.len() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        cx.write_buffer(uniform, 0, &bytes);
        let bind = |view: &wgpu::TextureView| {
            cx.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &p.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&p.sampler),
                    },
                ],
            })
        };
        let horizontal = bind(&back);
        if !blur {
            let mut pass = cx.begin_pass();
            pass.set_pipeline(&p.glass);
            pass.set_bind_group(0, &horizontal, &[]);
            pass.draw(0..4, 0..1);
            return;
        }
        let scratch = &self.scratch.as_ref().unwrap().view;
        let vertical = bind(scratch);
        // Render horizontal blur only over the union of surfaces + kernel padding.
        let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for (i, s) in surfaces.iter().enumerate() {
            if !state.visible[i] {
                continue;
            }
            let mut s = *s;
            s.rect.x += state.offsets[i][0];
            s.rect.y += state.offsets[i][1];
            let padding = material.support() + state.group_width;
            bounds[0] = bounds[0].min(s.rect.x - padding);
            bounds[1] = bounds[1].min(s.rect.y - padding);
            bounds[2] = bounds[2].max(s.rect.x + s.rect.w + padding);
            bounds[3] = bounds[3].max(s.rect.y + s.rect.h + padding);
        }
        let x = (site.rect[0] + bounds[0] * site.scale)
            .floor()
            .max(0.0)
            .min(site.size[0] as f32) as u32;
        let y = (site.rect[1] + bounds[1] * site.scale)
            .floor()
            .max(0.0)
            .min(site.size[1] as f32) as u32;
        let right = (site.rect[0] + bounds[2] * site.scale)
            .ceil()
            .max(x as f32)
            .min(site.size[0] as f32) as u32;
        let bottom = (site.rect[1] + bounds[3] * site.scale)
            .ceil()
            .max(y as f32)
            .min(site.size[1] as f32) as u32;
        if right <= x || bottom <= y {
            return;
        }
        stats.blur_pixels += u64::from(right - x) * u64::from(bottom - y);
        {
            let mut pass = cx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shared-horizontal-glass-blur"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: scratch,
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
            pass.set_scissor_rect(x, y, right - x, bottom - y);
            pass.set_pipeline(&p.blur);
            pass.set_bind_group(0, &horizontal, &[]);
            pass.draw(0..4, 0..1);
        }
        let mut pass = cx.begin_pass();
        pass.set_pipeline(&p.glass);
        pass.set_bind_group(0, &vertical, &[]);
        pass.draw(0..4, 0..1);
    }
}
