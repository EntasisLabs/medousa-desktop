//! Light-driven shadows: an elevated card darkens the page away from the
//! light, farther the higher it is, and follows the light when it moves.

use rndr_core::light::Elevation;
use rndr_core::{set_parent, Absolute, Color, Layout, LightEnvironment, Sim, Size, Viewport};
use rndr_render::{ExportError, Exporter, RgbaImage};

const PAGE: Color = Color::rgb(0.8, 0.8, 0.8);

fn render(height: Option<f32>, light: Option<[f32; 3]>) -> RgbaImage {
    let mut sim = Sim::new();
    sim.world().insert_resource(Viewport::new(200.0, 200.0));
    if let Some(direction) = light {
        sim.world().insert_resource(LightEnvironment {
            direction,
            exposure: 1.0,
        });
    }
    let root = sim.world().spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
        PAGE,
    ));
    let card = sim.world().spawn((
        Layout {
            width: Size::Px(80.0),
            height: Size::Px(80.0),
            ..Layout::column()
        },
        Absolute {
            left: Some(60.0),
            top: Some(60.0),
            ..Absolute::default()
        },
        Color::rgb(1.0, 1.0, 1.0),
    ));
    if let Some(h) = height {
        sim.world().insert(card, Elevation(h));
    }
    set_parent(sim.world(), card, root);
    sim.update();
    let mut exporter = match Exporter::new() {
        Ok(exporter) => exporter,
        Err(ExportError::NoAdapter) => panic!("no graphics adapter"),
        Err(err) => panic!("{err}"),
    };
    let frame = rndr_paint::frame(&mut sim.app);
    exporter
        .render_frame(Some(sim.world()), &frame, 200, 200, 1.0)
        .expect("render")
}

/// Red channel of the page at a point: lower is darker.
fn page(image: &RgbaImage, x: u32, y: u32) -> i32 {
    i32::from(image.rgba[((y * image.width + x) * 4) as usize])
}

#[test]
fn no_elevation_no_shadow() {
    let flat = render(None, None);
    assert_eq!(page(&flat, 150, 150), page(&flat, 10, 10));
}

#[test]
fn the_shadow_falls_away_from_the_light() {
    // Default light comes from the top left: shadow below and right.
    let lit = render(Some(16.0), None);
    let base = page(&lit, 10, 10);
    // Just outside the middle of each edge.
    let below = page(&lit, 100, 146);
    let above = page(&lit, 100, 54);
    // Soft shadows blend in linear light, so a few percent reads as a
    // dozen sRGB levels here.
    assert!(below < base - 8, "{below} vs {base}");
    assert!(below < above - 6, "away from the light: {below} vs {above}");
    // Light from the top right: the shadow moves from the right to the left.
    let moved = render(Some(16.0), Some([0.4, -0.6, -1.0]));
    let (left, right) = (page(&moved, 54, 100), page(&moved, 146, 100));
    assert!(left < right - 6, "follows the light: {left} vs {right}");
}

#[test]
fn a_higher_card_casts_a_farther_shadow() {
    // Well outside the card, the higher one darkens the page more.
    let low = render(Some(4.0), None);
    let high = render(Some(32.0), None);
    let (h, l) = (page(&high, 100, 160), page(&low, 100, 160));
    assert!(h < l - 4, "farther: {h} vs {l}");
}

/// A glass card at (40, 60) 80×80 on the page; optionally a red emissive
/// square to its right.
fn glass_scene(emit: bool) -> RgbaImage {
    let mut sim = Sim::new();
    sim.world().insert_resource(Viewport::new(240.0, 200.0));
    let root = sim.world().spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
        PAGE,
    ));
    let glass = sim.world().spawn((
        Layout {
            width: Size::Px(80.0),
            height: Size::Px(80.0),
            ..Layout::column()
        },
        Absolute {
            left: Some(40.0),
            top: Some(60.0),
            ..Absolute::default()
        },
        rndr_core::Radius(16.0),
        rndr_core::Material::glass(),
    ));
    set_parent(sim.world(), glass, root);
    if emit {
        let lamp = sim.world().spawn((
            Layout {
                width: Size::Px(30.0),
                height: Size::Px(30.0),
                ..Layout::column()
            },
            Absolute {
                left: Some(150.0),
                top: Some(85.0),
                ..Absolute::default()
            },
            Color::rgb(1.0, 0.1, 0.1),
            rndr_core::light::Emissive::new(Color::rgb(1.0, 0.0, 0.0)).intensity(1.5),
        ));
        set_parent(sim.world(), lamp, root);
    }
    sim.update();
    let mut exporter = match Exporter::new() {
        Ok(exporter) => exporter,
        Err(ExportError::NoAdapter) => panic!("no graphics adapter"),
        Err(err) => panic!("{err}"),
    };
    let frame = rndr_paint::frame(&mut sim.app);
    exporter
        // At 2x: light positions must agree with the shader at any scale.
        .render_frame(Some(sim.world()), &frame, 480, 400, 2.0)
        .expect("render")
}

fn rgb(image: &RgbaImage, x: u32, y: u32) -> [i32; 3] {
    let i = ((y * image.width + x) * 4) as usize;
    [0, 1, 2].map(|c| i32::from(image.rgba[i + c]))
}

#[test]
fn glass_picks_up_a_nearby_emitters_colour_on_the_facing_rim() {
    let plain = glass_scene(false);
    let lit = glass_scene(true);
    // Just inside the glass's right rim, level with the lamp.
    let (p, l) = (rgb(&plain, 236, 200), rgb(&lit, 236, 200));
    let redder = (l[0] - l[1]) - (p[0] - p[1]);
    assert!(redder > 15, "rim tinted toward the lamp: {p:?} → {l:?}");
    // The far rim gets much less.
    let (pf, lf) = (rgb(&plain, 84, 200), rgb(&lit, 84, 200));
    let far = (lf[0] - lf[1]) - (pf[0] - pf[1]);
    assert!(far < redder / 2, "far rim {far} vs near {redder}");
}

/// Glass on a red-to-blue backdrop, at the page root or inside a parent
/// group made by `group`.
fn glass_in_group(group: Option<fn(&mut Sim, rndr_core::Entity)>, with_glass: bool) -> RgbaImage {
    let mut sim = Sim::new();
    sim.world().insert_resource(Viewport::new(200.0, 200.0));
    let root = sim.world().spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
        Color::rgb(0.5, 0.3, 0.6),
        rndr_core::Gradient::Linear {
            angle: 0.0,
            stops: vec![
                rndr_core::GradientStop::new(0.0, Color::rgb(0.9, 0.2, 0.2)),
                rndr_core::GradientStop::new(1.0, Color::rgb(0.2, 0.3, 0.9)),
            ],
        },
    ));
    let parent = match group {
        Some(make) => {
            let p = sim.world().spawn((
                Layout {
                    width: Size::Fill,
                    height: Size::Fill,
                    ..Layout::column()
                },
                Absolute::fill(0.0),
            ));
            make(&mut sim, p);
            set_parent(sim.world(), p, root);
            p
        }
        None => root,
    };
    if with_glass {
        let card = sim.world().spawn((
            Layout {
                width: Size::Px(100.0),
                height: Size::Px(100.0),
                ..Layout::column()
            },
            Absolute {
                left: Some(50.0),
                top: Some(50.0),
                ..Absolute::default()
            },
            rndr_core::Radius(16.0),
            rndr_core::Material::glass(),
        ));
        set_parent(sim.world(), card, parent);
    }
    sim.update();
    let mut exporter = match Exporter::new() {
        Ok(exporter) => exporter,
        Err(ExportError::NoAdapter) => panic!("no graphics adapter"),
        Err(err) => panic!("{err}"),
    };
    let frame = rndr_paint::frame(&mut sim.app);
    exporter
        .render_frame(Some(sim.world()), &frame, 200, 200, 1.0)
        .expect("render")
}

#[test]
fn glass_inside_a_blurred_group_refracts_the_scene_behind_it() {
    let plain = glass_in_group(None, true);
    let blurred = glass_in_group(
        Some(|s, p| {
            s.world().insert(p, rndr_core::Blur(6.0));
        }),
        true,
    );
    // It used to sample an empty offscreen layer and come out near black.
    let (a, b) = (rgb(&plain, 100, 100), rgb(&blurred, 100, 100));
    assert!(
        a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 3),
        "{a:?} vs {b:?}"
    );
}

#[test]
fn glass_inside_a_faded_group_fades_with_it() {
    let bare = rgb(&glass_in_group(None, false), 100, 80);
    let plain = rgb(&glass_in_group(None, true), 100, 80);
    let faded = rgb(
        &glass_in_group(
            Some(|s, p| {
                s.world().insert(p, rndr_core::Opacity(0.5));
            }),
            true,
        ),
        100,
        80,
    );
    // Halfway between the bare backdrop and full glass, channel by channel.
    for c in 0..3 {
        let (lo, hi) = (bare[c].min(plain[c]), bare[c].max(plain[c]));
        assert!(
            faded[c] >= lo - 2 && faded[c] <= hi + 2,
            "channel {c}: {bare:?} → {faded:?} → {plain:?}"
        );
    }
    assert_ne!(faded, plain, "not full glass");
}
