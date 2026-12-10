//! Pixels for `fx::Aurora` and `fx::Sparkles`: they draw, move over time,
//! and hold still under reduced motion.

use std::time::Duration;

use rndr_core::fx::{Aurora, Sparkles};
use rndr_core::motion::MotionSettings;
use rndr_core::{set_parent, Color, Entity, Layout, Sim, Size, Viewport};
use rndr_render::{ExportError, Exporter, RgbaImage};

const SCALE: u32 = 1;
const NIGHT: Color = Color::rgb(0.02, 0.03, 0.06);

fn render(at_ms: u64, reduced: bool, add: impl Fn(&mut Sim, Entity)) -> RgbaImage {
    let mut sim = Sim::new();
    sim.world().insert_resource(Viewport::new(200.0, 120.0));
    if reduced {
        sim.world().insert_resource(MotionSettings {
            reduced_motion: true,
            ..Default::default()
        });
    }
    let root = sim.world().spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
        NIGHT,
    ));
    let node = sim.world().spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
        NIGHT,
    ));
    set_parent(sim.world(), node, root);
    add(&mut sim, node);
    sim.update();
    sim.advance(Duration::from_millis(at_ms));
    sim.update();
    let mut exporter = match Exporter::new() {
        Ok(exporter) => exporter,
        Err(ExportError::NoAdapter) => panic!("no graphics adapter"),
        Err(err) => panic!("{err}"),
    };
    let frame = rndr_paint::frame(&mut sim.app);
    exporter
        .render_frame(
            Some(sim.world()),
            &frame,
            200 * SCALE,
            120 * SCALE,
            SCALE as f32,
        )
        .expect("render")
}

/// Sum of every pixel's brightest channel above the night fill.
fn light(image: &RgbaImage) -> u64 {
    image
        .rgba
        .chunks(4)
        .map(|p| u64::from(p[0].max(p[1]).max(p[2]).saturating_sub(20)))
        .sum()
}

fn aurora(animated: bool) -> impl Fn(&mut Sim, Entity) {
    move |sim, node| {
        let a = Aurora::new([
            Color::rgb(0.1, 0.9, 0.5),
            Color::rgb(0.2, 0.6, 1.0),
            Color::rgb(0.7, 0.3, 0.9),
        ]);
        sim.world()
            .insert(node, if animated { a.animated() } else { a });
    }
}

fn sparkles(animated: bool) -> impl Fn(&mut Sim, Entity) {
    move |sim, node| {
        let s = Sparkles::new(Color::rgb(1.0, 1.0, 1.0))
            .density(30.0)
            .size(6.0);
        sim.world()
            .insert(node, if animated { s.animated() } else { s });
    }
}

#[test]
fn aurora_lights_the_night_and_drifts_unless_motion_is_reduced() {
    let dark = render(0, false, |_, _| {});
    let lit = render(0, false, aurora(false));
    assert!(light(&lit) > light(&dark) + 50_000, "curtains add light");
    let a = render(100, false, aurora(true));
    let b = render(1600, false, aurora(true));
    assert_ne!(a.rgba, b.rgba, "drifts");
    let c = render(100, true, aurora(true));
    let d = render(1600, true, aurora(true));
    assert_eq!(c.rgba, d.rgba, "still under reduced motion");
}

#[test]
fn sparkles_draw_stars_and_twinkle_unless_motion_is_reduced() {
    let dark = render(0, false, |_, _| {});
    let stars = render(0, false, sparkles(false));
    let bright = stars.rgba.chunks(4).filter(|p| p[0] > 180).count();
    assert!(bright > 10 && light(&dark) == 0, "stars appear: {bright}");
    let a = render(100, false, sparkles(true));
    let b = render(900, false, sparkles(true));
    assert_ne!(a.rgba, b.rgba, "twinkles");
    let c = render(100, true, sparkles(true));
    let d = render(900, true, sparkles(true));
    assert_eq!(c.rgba, d.rgba, "still under reduced motion");
}

#[test]
fn white_stays_white_in_built_in_effects() {
    // 0xFFFFFF once decoded as black: the shader added 0.5 to an exact
    // integer that f32 could not hold.
    let image = render(0, false, |sim, node| {
        sim.world().insert(
            node,
            rndr_core::fx::MeshGradient::new([Color::rgb(1.0, 1.0, 1.0); 3]),
        );
    });
    let i = ((60 * image.width + 100) * 4) as usize;
    let px = &image.rgba[i..i + 3];
    assert!(px.iter().all(|c| *c >= 250), "white: {px:?}");
}
