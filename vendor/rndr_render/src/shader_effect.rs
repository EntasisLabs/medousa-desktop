//! A [`GpuEffect`] from a fragment shader and named, typed inputs.

use std::collections::HashMap;
use std::sync::Arc;

use rndr_core::Color;

use crate::color::color_for_surface;
use crate::{EffectContext, EffectSite, GpuEffect};

/// What one input holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputType {
    /// One number, `f32` in the shader. A `bool` sets it to 0 or 1.
    F32,
    /// Two numbers, `vec2<f32>`.
    Vec2,
    /// Four numbers, `vec4<f32>`.
    Vec4,
    /// A [`Color`], `vec4<f32>` as the target wants it: linear on a linear
    /// target, with straight alpha.
    Color,
    /// That many `vec4<f32>`s, `array<vec4<f32>, n>`.
    Vec4s(u32),
}

impl InputType {
    /// Alignment and size in bytes, in WGSL's uniform layout.
    fn layout(self) -> (u32, u32) {
        match self {
            Self::F32 => (4, 4),
            Self::Vec2 => (8, 8),
            Self::Vec4 | Self::Color => (16, 16),
            Self::Vec4s(n) => (16, 16 * n.max(1)),
        }
    }

    fn wgsl(self) -> String {
        match self {
            Self::F32 => "f32".into(),
            Self::Vec2 => "vec2<f32>".into(),
            Self::Vec4 | Self::Color => "vec4<f32>".into(),
            Self::Vec4s(n) => format!("array<vec4<f32>, {}>", n.max(1)),
        }
    }
}

#[derive(Clone, Debug)]
struct Field {
    name: String,
    ty: InputType,
    /// Offset in `f32`s.
    at: usize,
}

/// The named inputs an effect's shader reads, in order.
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    fields: Vec<Field>,
    /// Bytes, a multiple of 16.
    size: u32,
}

impl Inputs {
    /// No inputs.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add an input named `name`, a WGSL identifier not used before.
    ///
    /// # Panics
    ///
    /// When `name` is taken or isn't an identifier.
    pub fn input(mut self, name: &str, ty: InputType) -> Self {
        let ident = name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        assert!(ident, "input `{name}` isn't a WGSL identifier");
        assert!(
            self.fields.iter().all(|f| f.name != name),
            "input `{name}` is named twice"
        );
        let end = self
            .fields
            .last()
            .map_or(0, |f| f.at as u32 * 4 + f.ty.layout().1);
        let (align, size) = ty.layout();
        let at = end.div_ceil(align) * align;
        self.fields.push(Field {
            name: name.into(),
            ty,
            at: (at / 4) as usize,
        });
        self.size = (at + size).div_ceil(16) * 16;
        self
    }

    /// Add an [`InputType::F32`].
    pub fn f32(self, name: &str) -> Self {
        self.input(name, InputType::F32)
    }

    /// Add an [`InputType::Vec2`].
    pub fn vec2(self, name: &str) -> Self {
        self.input(name, InputType::Vec2)
    }

    /// Add an [`InputType::Vec4`].
    pub fn vec4(self, name: &str) -> Self {
        self.input(name, InputType::Vec4)
    }

    /// Add an [`InputType::Color`].
    pub fn color(self, name: &str) -> Self {
        self.input(name, InputType::Color)
    }

    /// Add an [`InputType::Vec4s`] of `count`.
    pub fn vec4s(self, name: &str, count: u32) -> Self {
        self.input(name, InputType::Vec4s(count))
    }

    /// The `Inputs` struct the shader reads, as WGSL.
    pub fn wgsl(&self) -> String {
        let mut out = String::from("struct Inputs {\n");
        for field in &self.fields {
            out.push_str(&format!("    {}: {},\n", field.name, field.ty.wgsl()));
        }
        if self.fields.is_empty() {
            out.push_str("    unused: vec4<f32>,\n");
        }
        out.push('}');
        out
    }

    /// Size in bytes of the block the shader reads.
    pub fn size(&self) -> u32 {
        self.size.max(16)
    }

    /// Zeroed values for a target in `format`.
    pub fn values(self: &Arc<Self>, format: wgpu::TextureFormat) -> Values {
        Values {
            inputs: Arc::clone(self),
            floats: vec![0.0; self.size() as usize / 4],
            format,
        }
    }

    fn field(&self, name: &str) -> &Field {
        self.fields
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("no input named `{name}`"))
    }
}

/// A value for one input.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    /// For an [`InputType::F32`].
    F32(f32),
    /// For an [`InputType::Vec2`].
    Vec2([f32; 2]),
    /// For an [`InputType::Vec4`], or one of an [`InputType::Vec4s`].
    Vec4([f32; 4]),
    /// For an [`InputType::Color`].
    Color(Color),
}

impl From<f32> for Value {
    fn from(v: f32) -> Self {
        Self::F32(v)
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Self::F32(f32::from(u8::from(v)))
    }
}

impl From<[f32; 2]> for Value {
    fn from(v: [f32; 2]) -> Self {
        Self::Vec2(v)
    }
}

impl From<[f32; 4]> for Value {
    fn from(v: [f32; 4]) -> Self {
        Self::Vec4(v)
    }
}

impl From<Color> for Value {
    fn from(v: Color) -> Self {
        Self::Color(v)
    }
}

/// One frame's values for an effect's [`Inputs`], laid out as its shader
/// reads them. Inputs not set are zero.
#[derive(Clone, Debug)]
pub struct Values {
    inputs: Arc<Inputs>,
    floats: Vec<f32>,
    format: wgpu::TextureFormat,
}

impl Values {
    /// Set the input named `name`.
    ///
    /// # Panics
    ///
    /// When there's no such input, or `value` isn't its type. Set one of an
    /// [`InputType::Vec4s`] with [`Self::set_at`].
    pub fn set(&mut self, name: &str, value: impl Into<Value>) {
        let field = self.inputs.field(name).clone();
        let value = value.into();
        let floats: Vec<f32> = match (field.ty, value) {
            (InputType::F32, Value::F32(v)) => vec![v],
            (InputType::Vec2, Value::Vec2(v)) => v.to_vec(),
            (InputType::Vec4, Value::Vec4(v)) => v.to_vec(),
            (InputType::Color, Value::Color(c)) => color_for_surface(c, self.format).to_vec(),
            (ty, value) => panic!("input `{name}` is {ty:?}, not {value:?}"),
        };
        self.floats[field.at..field.at + floats.len()].copy_from_slice(&floats);
    }

    /// Set the `index`th of the [`InputType::Vec4s`] named `name`. One past
    /// its end is ignored, so an app can fill as many as there are.
    ///
    /// # Panics
    ///
    /// When there's no such input or it isn't an [`InputType::Vec4s`].
    pub fn set_at(&mut self, name: &str, index: usize, value: [f32; 4]) {
        let field = self.inputs.field(name);
        let InputType::Vec4s(count) = field.ty else {
            panic!("input `{name}` is {:?}, not a list of vec4", field.ty);
        };
        if index < count as usize {
            let at = field.at + index * 4;
            self.floats[at..at + 4].copy_from_slice(&value);
        }
    }

    /// What the shader reads for `name`, as numbers: one for an
    /// [`InputType::F32`], four for each `vec4`.
    pub fn get(&self, name: &str) -> &[f32] {
        let field = self.inputs.field(name);
        let len = field.ty.layout().1 as usize / 4;
        &self.floats[field.at..field.at + len]
    }

    /// The block as the shader reads it.
    pub fn bytes(&self) -> Vec<u8> {
        self.floats.iter().flat_map(|v| v.to_le_bytes()).collect()
    }
}

const PRELUDE: &str = r#"
struct Site {
    rect: vec4<f32>,
    data: vec4<f32>,
    size: vec2<f32>,
    scale: f32,
    time: f32,
}
@group(0) @binding(0) var<uniform> site: Site;
@group(0) @binding(1) var<uniform> inputs: Inputs;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32(i & 1u), f32((i >> 1u) & 1u));
    let ndc = (site.rect.xy + corner * site.rect.zw) / site.size * 2.0 - 1.0;
    return vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
}
"#;

type Fill = Box<dyn FnMut(&EffectSite, &mut Values) + Send>;

/// A [`GpuEffect`] that shades its slot with a fragment shader reading
/// named [`Inputs`].
///
/// An app effect that only shades its slot needs a pipeline for each
/// target, a uniform buffer and its bind group, and a quad over the slot,
/// and it has to pack its values in the exact layout the shader's struct
/// has. [`ShaderEffect`] does all of that: the app names its [`Inputs`],
/// writes `fs`, and sets [`Values`] by name each frame. The struct in the
/// shader is written from the same [`Inputs`], so the two can't drift
/// apart, and colours are converted for the target as the renderer's own
/// are.
///
/// The shader sees two uniforms:
///
/// ```wgsl
/// struct Site {
///     rect: vec4<f32>,   // the slot, [x, y, w, h] in target pixels
///     data: vec4<f32>,   // the slot's EffectSlot::data
///     size: vec2<f32>,   // the target's size in pixels
///     scale: f32,        // target pixels per logical point
///     time: f32,         // Time::now in seconds
/// }
/// var<uniform> site: Site;
/// var<uniform> inputs: Inputs; // one field for each input, in order
/// ```
///
/// and must define `@fragment fn fs(@builtin(position) frag: vec4<f32>)
/// -> @location(0) vec4<f32>`, returning premultiplied colour. It draws over
/// what is beneath the slot and doesn't read it.
///
/// ```no_run
/// use rndr_render::{GpuEffects, Inputs, ShaderEffect};
/// use rndr_core::Color;
///
/// let inputs = Inputs::new().color("tint").f32("glow").vec4s("spots", 8);
/// let effect = ShaderEffect::new(
///     "glow",
///     inputs,
///     "@fragment fn fs(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
///         return inputs.tint * inputs.glow;
///     }",
///     |_site, values| {
///         values.set("tint", Color::rgb(0.4, 0.6, 1.0));
///         values.set("glow", 0.5);
///         values.set_at("spots", 0, [10.0, 10.0, 4.0, 1.0]);
///     },
/// );
/// let mut effects = GpuEffects::new();
/// effects.insert(7, effect);
/// ```
pub struct ShaderEffect {
    label: String,
    source: String,
    inputs: Arc<Inputs>,
    fill: Fill,
    pipes: HashMap<(wgpu::TextureFormat, u32), (wgpu::RenderPipeline, wgpu::BindGroupLayout)>,
}

impl ShaderEffect {
    /// An effect called `label` whose shader is `fragment`, reading
    /// `inputs`. Each time a slot draws, `fill` sets that frame's values.
    pub fn new(
        label: &str,
        inputs: Inputs,
        fragment: &str,
        fill: impl FnMut(&EffectSite, &mut Values) + Send + 'static,
    ) -> Self {
        let source = format!("{}\n{PRELUDE}\n{fragment}\n", inputs.wgsl());
        Self {
            label: label.into(),
            source,
            inputs: Arc::new(inputs),
            fill: Box::new(fill),
            pipes: HashMap::new(),
        }
    }

    /// The whole shader: the inputs' struct, the site and the quad, then
    /// the fragment.
    pub fn source(&self) -> &str {
        &self.source
    }

    fn pipeline(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        samples: u32,
    ) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout) {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(&self.label),
            source: wgpu::ShaderSource::Wgsl(self.source.as_str().into()),
        });
        let uniform = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(&self.label),
            entries: &[uniform(0), uniform(1)],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(&self.label),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(&self.label),
            layout: Some(&pipeline_layout),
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
        (pipe, layout)
    }
}

impl GpuEffect for ShaderEffect {
    fn draw(&mut self, cx: &mut EffectContext<'_>) {
        let site = cx.site;
        let key = (site.format, site.samples);
        if !self.pipes.contains_key(&key) {
            let built = self.pipeline(cx.device, site.format, site.samples);
            self.pipes.insert(key, built);
        }
        let mut values = self.inputs.values(site.format);
        (self.fill)(&site, &mut values);
        let site_block: Vec<u8> = [
            site.rect[0],
            site.rect[1],
            site.rect[2],
            site.rect[3],
            site.data[0],
            site.data[1],
            site.data[2],
            site.data[3],
            site.size[0] as f32,
            site.size[1] as f32,
            site.scale,
            site.time,
        ]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
        let buffer = |bytes: &[u8]| {
            cx.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&self.label),
                size: bytes.len() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let input_block = values.bytes();
        let (site_buffer, input_buffer) = (buffer(&site_block), buffer(&input_block));
        cx.write_buffer(&site_buffer, 0, &site_block);
        cx.write_buffer(&input_buffer, 0, &input_block);
        let (pipe, layout) = &self.pipes[&key];
        let bind = cx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(&self.label),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: site_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: input_buffer.as_entire_binding(),
                },
            ],
        });
        let mut pass = cx.begin_pass();
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..4, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_are_laid_out_as_wgsl_lays_out_a_uniform_struct() {
        let inputs = Arc::new(
            Inputs::new()
                .f32("count")
                .vec2("pan")
                .vec4("orb")
                .f32("time")
                .vec4s("hues", 3)
                .color("base"),
        );
        // count at 0, pan aligned to 8, orb to 16, time after it, hues
        // aligned to 16 again, base after them.
        let at: Vec<usize> = inputs.fields.iter().map(|f| f.at * 4).collect();
        assert_eq!(at, [0, 8, 16, 32, 48, 96]);
        assert_eq!(inputs.size(), 112);
        assert_eq!(
            inputs.wgsl(),
            "struct Inputs {\n    count: f32,\n    pan: vec2<f32>,\n    orb: vec4<f32>,\n    \
             time: f32,\n    hues: array<vec4<f32>, 3>,\n    base: vec4<f32>,\n}"
        );
        let mut values = inputs.values(wgpu::TextureFormat::Rgba8UnormSrgb);
        values.set("count", 3.0);
        values.set("pan", [1.0, 2.0]);
        values.set("time", true);
        values.set_at("hues", 1, [5.0, 6.0, 7.0, 8.0]);
        values.set_at("hues", 3, [9.0; 4]);
        values.set("base", Color::rgba(1.0, 0.5, 0.0, 0.25));
        assert_eq!(values.get("count"), [3.0]);
        assert_eq!(values.get("pan"), [1.0, 2.0]);
        assert_eq!(values.get("time"), [1.0]);
        assert_eq!(values.get("hues")[4..8], [5.0, 6.0, 7.0, 8.0]);
        assert_eq!(values.get("hues")[8..], [0.0; 4], "past the end: ignored");
        // A linear target takes colours linear, alpha straight.
        let base = values.get("base");
        assert_eq!([base[0], base[2], base[3]], [1.0, 0.0, 0.25]);
        assert!((base[1] - 0.214).abs() < 0.001, "{base:?}");
        assert_eq!(values.bytes().len(), 112);
    }

    #[test]
    fn no_inputs_still_make_a_block() {
        let inputs = Inputs::new();
        assert_eq!(inputs.size(), 16);
        assert!(inputs.wgsl().contains("unused: vec4<f32>"));
    }

    #[test]
    #[should_panic(expected = "input `pan` is Vec2, not F32(1.0)")]
    fn a_value_of_the_wrong_type_is_refused() {
        let inputs = Arc::new(Inputs::new().vec2("pan"));
        inputs
            .values(wgpu::TextureFormat::Rgba8Unorm)
            .set("pan", 1.0);
    }

    #[test]
    #[should_panic(expected = "input `pan` is named twice")]
    fn an_input_is_named_once() {
        let _ = Inputs::new().vec2("pan").f32("pan");
    }
}
