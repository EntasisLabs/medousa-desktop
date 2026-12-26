//! The person's face: a small lit sphere whose surface carries the colours of
//! how their memories felt, behind their initials in the rail and on their
//! profile.
//!
//! The profile sets a [`Orb`], and the effect registered for [`AVATAR`] reads
//! it when the renderer reaches a slot, filling whatever size that is.
use rndr_core::World;
use rndr_render::{GpuEffects, Inputs, ShaderEffect, Values};
use std::sync::{Arc, Mutex};

/// The avatar's `EffectSlot` id.
pub(super) const AVATAR: u64 = 0x5052_4156;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Orb {
    /// Each part of a posture's colour, and how strong that part was.
    pub hues: [[f32; 4]; 5],
}

/// The orb the profile sets and the effect reads.
#[derive(Clone, Default)]
pub(super) struct Shared(Arc<Mutex<Orb>>);

impl Shared {
    pub(super) fn set(&self, orb: Orb) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = orb;
    }
    pub(super) fn get(&self) -> Orb {
        *self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Registers the effect and returns the orb it reads.
pub(super) fn install(w: &mut World) -> Shared {
    let shared = Shared::default();
    if w.resource::<GpuEffects>().is_none() {
        w.insert_resource(GpuEffects::new());
    }
    if let Some(effects) = w.resource_mut::<GpuEffects>() {
        let orb = shared.clone();
        effects.insert(
            AVATAR,
            ShaderEffect::new("profile-avatar", inputs(), SHADER, move |_, values| {
                fill(&orb.get(), values)
            }),
        );
    }
    shared
}

fn inputs() -> Inputs {
    Inputs::new().vec4s("hues", 5)
}

fn fill(orb: &Orb, values: &mut Values) {
    for (k, h) in orb.hues.iter().enumerate() {
        values.set_at("hues", k, *h);
    }
}

const SHADER: &str = r#"
fn arc(a: f32, b: f32) -> f32 {
    let d = a - b;
    return abs(atan2(sin(d), cos(d)));
}

@fragment
fn fs(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let scale = site.scale;
    let size = site.rect.zw / scale;
    let radius = min(size.x, size.y) * 0.5 - 1.5;
    let o = ((frag.xy - site.rect.xy) / scale - size * 0.5) / radius;
    let r = length(o);
    if (r >= 1.0) {
        return vec4<f32>(0.0);
    }
    var mean = vec3<f32>(0.0);
    var total = 0.0;
    for (var k = 0; k < 5; k++) {
        mean += inputs.hues[k].rgb * (inputs.hues[k].w + 0.05);
        total += inputs.hues[k].w + 0.05;
    }
    mean = mean / total;
    let z = sqrt(1.0 - r * r);
    let normal = vec3<f32>(o, z);
    // Each colour takes its own side of the sphere and runs into the next.
    let a = atan2(normal.y, normal.x) + normal.z * 1.4;
    var c = vec3<f32>(0.0);
    var sum = 0.0;
    for (var k = 0; k < 5; k++) {
        let d = arc(a, f32(k) * 1.2566 - 1.5708);
        let w = (inputs.hues[k].w + 0.05) * exp(-d * d * 1.6);
        c += inputs.hues[k].rgb * w;
        sum += w;
    }
    c = c / max(sum, 0.0001);
    let lamp = max(dot(normal, normalize(vec3<f32>(-0.45, -0.55, 0.75))), 0.0);
    let rim = pow(1.0 - z, 2.2);
    c = c * (0.35 + 0.6 * lamp) + vec3<f32>(1.0) * pow(lamp, 32.0) * 0.3 + mean * rim * 0.35;
    return vec4<f32>(c, 1.0) * clamp((1.0 - r) * radius * scale / 1.5, 0.0, 1.0);
}
"#;
