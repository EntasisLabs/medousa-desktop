//! Rounds the orb's picture to the corners the space's sky has.
//!
//! The orb fills its box, and RNDR rounds painted boxes but not what an
//! effect draws. So this draws the orb, then puts back what was behind it
//! outside the corners: once to cut the orb away there, once to add what was
//! behind, which holds where that is see-through too.
use rndr_render::{EffectContext, GpuEffect, wgpu};
use rndr_space::gpu::SpaceEffect;

pub(super) struct Rounded {
    orb: SpaceEffect,
    made: Option<Made>,
}

struct Made {
    format: wgpu::TextureFormat,
    samples: u32,
    inputs: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    cut: wgpu::RenderPipeline,
    fill: wgpu::RenderPipeline,
}

impl Rounded {
    pub(super) fn new(orb: SpaceEffect) -> Self {
        Self { orb, made: None }
    }
}

impl GpuEffect for Rounded {
    /// The slot's first value is the radius, in points.
    fn draw(&mut self, cx: &mut EffectContext<'_>) {
        self.orb.draw(cx);
        let site = cx.site;
        let radius = site.data[0] * site.scale;
        if radius <= 0. || !cx.can_render(site.format, site.samples) {
            return;
        }
        // Without a copy of what's behind, the corners stay square.
        let Some(behind) = cx.backdrop().cloned() else {
            return;
        };
        if (self.made.as_ref())
            .is_some_and(|m| (m.format, m.samples) != (site.format, site.samples))
        {
            self.made = None;
        }
        let made = self
            .made
            .get_or_insert_with(|| Made::new(cx.device, site.format, site.samples));
        let [x, y, w, h] = site.rect;
        let radius = radius.min(w.min(h) / 2.);
        let bytes: Vec<u8> = [x, y, w, h, radius, 0., 0., 0.]
            .iter()
            .flat_map(|v| v.to_ne_bytes())
            .collect();
        cx.write_buffer(&made.inputs, 0, &bytes);
        let group = cx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("profile-orb-corners"),
            layout: &made.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: made.inputs.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&behind),
                },
            ],
        });
        let mut pass = cx.begin_pass();
        pass.set_bind_group(0, &group, &[]);
        for pipeline in [&made.cut, &made.fill] {
            pass.set_pipeline(pipeline);
            pass.draw(0..3, 0..1);
        }
    }
}

impl Made {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, samples: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("profile-orb-corners"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("profile-orb-corners"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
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
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let through = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("profile-orb-corners"),
            bind_group_layouts: &[Some(&layout)],
            ..Default::default()
        });
        let pipeline = |entry: &str, dst_factor: wgpu::BlendFactor| {
            let blend = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor,
                operation: wgpu::BlendOperation::Add,
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("profile-orb-corners"),
                layout: Some(&through),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState {
                            color: blend,
                            alpha: blend,
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            format,
            samples,
            inputs: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("profile-orb-corners"),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            cut: pipeline("cut", wgpu::BlendFactor::OneMinusSrcAlpha),
            fill: pipeline("fill", wgpu::BlendFactor::One),
            layout,
        }
    }
}

const SHADER: &str = r#"
struct Inputs { rect: vec4<f32>, radius: vec4<f32> }
@group(0) @binding(0) var<uniform> inputs: Inputs;
@group(0) @binding(1) var behind: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

// How much of this pixel is outside the corners. Inside is left alone.
fn outside(at: vec2<f32>) -> f32 {
    let r = inputs.radius.x;
    let half = inputs.rect.zw * 0.5;
    let q = abs(at - inputs.rect.xy - half) - (half - r);
    // Past the corner's square the edge is the box's own.
    if (min(q.x, q.y) <= 0.0) { discard; }
    let share = clamp(length(q) - r + 0.5, 0.0, 1.0);
    if (share <= 0.0) { discard; }
    return share;
}

@fragment
fn cut(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(0.0, 0.0, 0.0, outside(at.xy));
}

@fragment
fn fill(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(behind, vec2<i32>(at.xy), 0) * outside(at.xy);
}
"#;
