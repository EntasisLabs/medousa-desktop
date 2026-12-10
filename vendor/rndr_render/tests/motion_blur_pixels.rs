//! Motion blur: a moving card with `fx::MotionBlur` smears along its path
//! and stays sharp across it; at rest it is sharp.
use std::time::Duration;

use rndr_core::fx::MotionBlur;
use rndr_core::motion::{self, Curve, Easing, Prop};
use rndr_core::{set_parent, Absolute, Color, Entity, Layout, Sim, Size, Viewport};
use rndr_render::{ExportError, Exporter, RgbaImage};

fn scene() -> (Sim, Entity) {
    let mut sim = Sim::new();
    sim.world().insert_resource(Viewport::new(400.0, 120.0));
    let root = sim.world().spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
        Color::rgb(0.0, 0.0, 0.0),
    ));
    let card = sim.world().spawn((
        Layout {
            width: Size::Px(40.0),
            height: Size::Px(40.0),
            ..Layout::column()
        },
        Absolute {
            left: Some(20.0),
            top: Some(40.0),
            ..Absolute::default()
        },
        Color::rgb(1.0, 1.0, 1.0),
        MotionBlur::new().amount(2.0),
    ));
    set_parent(sim.world(), card, root);
    sim.update();
    (sim, card)
}

fn shoot(sim: &mut Sim) -> RgbaImage {
    let mut exporter = match Exporter::new() {
        Ok(exporter) => exporter,
        Err(ExportError::NoAdapter) => panic!("no graphics adapter"),
        Err(err) => panic!("{err}"),
    };
    let frame = rndr_paint::frame(&mut sim.app);
    exporter
        .render_frame(Some(sim.world()), &frame, 400, 120, 1.0)
        .expect("render")
}

fn lum(image: &RgbaImage, x: u32, y: u32) -> i32 {
    i32::from(image.rgba[((y * image.width + x) * 4) as usize])
}

/// Pixels between 15% and 85% white along a row and down a column through
/// the card's drawn centre: how soft its edges are each way.
fn softness(image: &RgbaImage, centre: [u32; 2]) -> (usize, usize) {
    let mid = |v: i32| (38..=217).contains(&v);
    let row = (0..image.width)
        .filter(|&x| mid(lum(image, x, centre[1])))
        .count();
    let col = (0..image.height)
        .filter(|&y| mid(lum(image, centre[0], y)))
        .count();
    (row, col)
}

#[test]
fn a_moving_card_smears_along_its_path_only() {
    let (mut s, card) = scene();
    // 300 points in half a second: 600 points a second, a 20-point smear.
    motion::animate(
        s.world(),
        card,
        Prop::X,
        300.0,
        Curve::tween(0.5, Easing::Linear),
    );
    for _ in 0..10 {
        s.advance(Duration::from_millis(16));
        s.update();
    }
    let x = motion::value(s.world(), card, Prop::X).unwrap();
    let smear = rndr_core::fx::smear(s.world(), card);
    assert!(
        (smear[0] - 20.0).abs() < 2.0 && smear[1] == 0.0,
        "{smear:?}"
    );
    let moving = shoot(&mut s);
    let centre = [(40.0 + x) as u32, 60];
    let (along, across) = softness(&moving, centre);
    assert!(along >= 16, "soft along the path: {along}");
    assert!(across <= 4, "sharp across it: {across}");
    // Once it stops, it is sharp both ways.
    for _ in 0..40 {
        s.advance(Duration::from_millis(16));
        s.update();
    }
    assert_eq!(rndr_core::fx::smear(s.world(), card), [0.0; 2]);
    let still = shoot(&mut s);
    let (along, across) = softness(&still, [340, 60]);
    assert!(along <= 4 && across <= 4, "sharp at rest: {along} {across}");
}

#[test]
fn reduced_motion_never_smears() {
    let (mut s, card) = scene();
    s.world().insert_resource(motion::MotionSettings {
        reduced_motion: true,
        ..Default::default()
    });
    // Move it by hand each frame: still no smear.
    for i in 0..5 {
        motion::set(s.world(), card, Prop::X, i as f32 * 20.0);
        s.advance(Duration::from_millis(16));
        s.update();
    }
    assert_eq!(rndr_core::fx::smear(s.world(), card), [0.0; 2]);
}
