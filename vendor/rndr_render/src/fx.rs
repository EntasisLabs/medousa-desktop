//! Built-in node effects ([`rndr_core::fx`]): drawn for their reserved slot
//! ids without app registration, by one shader with a mode per effect.
use crate::effect::EffectContext;
use std::collections::HashMap;

/// Whether `id` is a built-in effect the renderer draws itself.
pub(crate) fn is_builtin(id: u64) -> bool {
    rndr_core::fx::RESERVED.contains(&id)
}

struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

#[derive(Default)]
pub(crate) struct FxGpu {
    pipes: HashMap<(wgpu::TextureFormat, u32), Pipeline>,
    uniform: Option<wgpu::Buffer>,
}

impl FxGpu {
    pub(crate) fn draw(&mut self, cx: &mut EffectContext<'_>) {
        let site = cx.site;
        let mode = match site.id {
            rndr_core::fx::GLOW => 0.0,
            rndr_core::fx::SHIMMER => 1.0,
            rndr_core::fx::GRAIN => 2.0,
            rndr_core::fx::MESH_GRADIENT => 3.0,
            rndr_core::fx::COLOR_FIELD => 4.0,
            rndr_core::fx::AURORA => 5.0,
            rndr_core::fx::SPARKLES => 6.0,
            _ => return,
        };
        if site.data.iter().any(|v| !v.is_finite()) {
            return;
        }
        // A glow's quad grows by three standard deviations of its falloff.
        let margin = if site.id == rndr_core::fx::GLOW {
            site.data[1].max(0.0) * site.scale * 1.5
        } else {
            0.0
        };
        let values = [
            site.rect[0],
            site.rect[1],
            site.rect[2],
            site.rect[3],
            site.size[0] as f32,
            site.size[1] as f32,
            site.scale,
            site.time,
            site.data[0],
            site.data[1],
            site.data[2],
            site.data[3],
            mode,
            if crate::color::linear_working_space(site.format) {
                1.0
            } else {
                0.0
            },
            margin,
            0.0,
        ];
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let pipe = self
            .pipes
            .entry((site.format, site.samples))
            .or_insert_with(|| pipeline(cx.device, site.format, site.samples));
        let uniform = self.uniform.get_or_insert_with(|| {
            cx.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("builtin-fx"),
                size: bytes.len() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        cx.write_buffer(uniform, 0, &bytes);
        let bind = cx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipe.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let mut pass = cx.begin_pass();
        pass.set_pipeline(&pipe.pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..4, 0..1);
    }
}

fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat, samples: u32) -> Pipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("builtin-fx"),
        source: wgpu::ShaderSource::Wgsl(include_str!("fx.wgsl").into()),
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("builtin-fx"),
        layout: Some(&pl),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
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
    });
    Pipeline { pipeline, layout }
}
