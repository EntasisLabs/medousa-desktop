//! Pixels for `Filters` and `BackdropFilters`: each filter's pattern, order,
//! corner masking and backdrop scope.

use rndr_core::{
    set_parent, Absolute, BackdropFilters, Color, Entity, Filter, Filters, Gradient, GradientStop,
    Layout, Radius, Sim, Size, Viewport,
};
use rndr_render::{ExportError, Exporter, RgbaImage};

const PAGE: Color = Color::rgb(0.05, 0.05, 0.05);

/// A 100×100 node at the origin on a dark page, built by `content`.
fn render(content: impl FnOnce(&mut Sim, Entity)) -> RgbaImage {
    let mut sim = Sim::new();
    sim.world().insert_resource(Viewport::new(120.0, 120.0));
    let root = sim.world().spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
        PAGE,
    ));
    let node = sim.world().spawn((Layout {
        width: Size::Px(100.0),
        height: Size::Px(100.0),
        ..Layout::column()
    },));
    set_parent(sim.world(), node, root);
    content(&mut sim, node);
    sim.update();
    let mut exporter = match Exporter::new() {
        Ok(exporter) => exporter,
        Err(ExportError::NoAdapter) => panic!("no graphics adapter"),
        Err(err) => panic!("{err}"),
    };
    let frame = rndr_paint::frame(&mut sim.app);
    exporter
        .render_frame(Some(sim.world()), &frame, 120, 120, 1.0)
        .expect("render")
}

fn px(image: &RgbaImage, x: u32, y: u32) -> [i32; 3] {
    let i = ((y * image.width + x) * 4) as usize;
    [0, 1, 2].map(|c| i32::from(image.rgba[i + c]))
}

fn near(got: [i32; 3], want: [i32; 3], tol: i32) -> bool {
    got.iter().zip(want).all(|(g, w)| (g - w).abs() <= tol)
}

fn fill(sim: &mut Sim, node: Entity, color: Color, filters: Vec<Filter>) {
    sim.world().insert(node, color);
    sim.world().insert(node, Filters::new(filters));
}

/// Black on the left to white on the right.
fn ramp(sim: &mut Sim, node: Entity) {
    sim.world().insert(node, Color::rgb(0.5, 0.5, 0.5));
    sim.world().insert(
        node,
        Gradient::Linear {
            angle: -std::f32::consts::FRAC_PI_2,
            stops: vec![
                GradientStop::new(0.0, Color::rgb(0.0, 0.0, 0.0)),
                GradientStop::new(1.0, Color::rgb(1.0, 1.0, 1.0)),
            ],
        },
    );
}

#[test]
fn duotone_maps_black_and_white_to_its_colours() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let dark = render(|s, n| {
        fill(
            s,
            n,
            Color::rgb(0.0, 0.0, 0.0),
            vec![Filter::duotone(red, blue)],
        )
    });
    assert!(
        near(px(&dark, 50, 50), [255, 0, 0], 3),
        "{:?}",
        px(&dark, 50, 50)
    );
    let light = render(|s, n| {
        fill(
            s,
            n,
            Color::rgb(1.0, 1.0, 1.0),
            vec![Filter::duotone(red, blue)],
        )
    });
    assert!(
        near(px(&light, 50, 50), [0, 0, 255], 3),
        "{:?}",
        px(&light, 50, 50)
    );
}

#[test]
fn grayscale_and_tint_follow_luma() {
    let grey = render(|s, n| fill(s, n, Color::rgb(1.0, 0.0, 0.0), vec![Filter::grayscale()]));
    // Rec. 709 luma of sRGB red is 0.2126.
    assert!(
        near(px(&grey, 50, 50), [54, 54, 54], 3),
        "{:?}",
        px(&grey, 50, 50)
    );
    let tinted = render(|s, n| {
        fill(
            s,
            n,
            Color::rgb(1.0, 1.0, 1.0),
            vec![Filter::Tint {
                color: Color::rgb(0.0, 1.0, 1.0),
                amount: 1.0,
            }],
        )
    });
    let t = px(&tinted, 50, 50);
    assert!(
        t[0] < 40 && t[1] > 200 && t[2] > 200,
        "white tinted cyan: {t:?}"
    );
}

#[test]
fn pixelate_makes_blocks_of_one_colour() {
    let image = render(|s, n| {
        ramp(s, n);
        s.world().insert(n, Filters::new([Filter::pixelate(20.0)]));
    });
    assert_eq!(px(&image, 2, 50), px(&image, 18, 50), "one block");
    assert_ne!(px(&image, 18, 50), px(&image, 22, 50), "the next block");
}

#[test]
fn a_one_bit_dither_uses_only_full_channels_and_keeps_the_mean() {
    let image = render(|s, n| fill(s, n, Color::rgb(0.5, 0.5, 0.5), vec![Filter::dither(2)]));
    let mut sum = 0;
    for y in 40..48 {
        for x in 40..48 {
            let [r, ..] = px(&image, x, y);
            assert!(r <= 2 || r >= 253, "only 0 or 255: {r}");
            sum += r;
        }
    }
    let mean = sum / 64;
    assert!((100..=156).contains(&mean), "mid grey on average: {mean}");
}

#[test]
fn halftone_puts_ink_at_cell_centres_and_paper_between() {
    let image = render(|s, n| {
        fill(
            s,
            n,
            Color::rgb(0.6, 0.6, 0.6),
            vec![Filter::Halftone {
                cell: 10.0,
                angle: 0.0,
                paper: Some(Color::rgb(1.0, 1.0, 1.0)),
            }],
        )
    });
    // Cells are anchored to the node: centres at 5, 15, …; corners at 10, 20.
    // 40% darkness makes dots well clear of the cell corners.
    assert!(
        near(px(&image, 25, 25), [153, 153, 153], 6),
        "ink {:?}",
        px(&image, 25, 25)
    );
    assert!(
        near(px(&image, 30, 30), [255, 255, 255], 6),
        "paper {:?}",
        px(&image, 30, 30)
    );
}

#[test]
fn scanlines_alternate_dark_and_light_rows() {
    let image = render(|s, n| {
        fill(
            s,
            n,
            Color::rgb(1.0, 1.0, 1.0),
            vec![Filter::Scanlines {
                spacing: 10.0,
                strength: 0.8,
                flicker: false,
            }],
        )
    });
    let line = px(&image, 50, 50)[0];
    let gap = px(&image, 50, 55)[0];
    assert!(gap > line + 100, "line {line} vs between {gap}");
}

#[test]
fn chromatic_aberration_fringes_red_outward_and_keeps_the_shape() {
    let image = render(|s, n| {
        s.world().insert(n, Color::rgb(0.0, 0.0, 0.0));
        let square = s.world().spawn((
            Layout {
                width: Size::Px(40.0),
                height: Size::Px(40.0),
                ..Layout::column()
            },
            Absolute {
                left: Some(30.0),
                top: Some(30.0),
                ..Absolute::default()
            },
            Color::rgb(1.0, 1.0, 1.0),
        ));
        set_parent(s.world(), square, n);
        s.world()
            .insert(n, Filters::new([Filter::chromatic_aberration(8.0)]));
    });
    // Just outside the square's left edge, red is read from further in.
    let [r, g, _] = px(&image, 28, 50);
    assert!(r > 150 && g < 40, "red fringe: {:?}", px(&image, 28, 50));
    assert!(
        near(px(&image, 110, 110), [13, 13, 13], 3),
        "page untouched"
    );
}

#[test]
fn filter_order_changes_the_result() {
    let duo = Filter::duotone(Color::rgb(0.1, 0.1, 0.4), Color::rgb(1.0, 0.8, 0.6));
    let dots = Filter::Halftone {
        cell: 10.0,
        angle: 0.0,
        paper: Some(Color::rgb(1.0, 1.0, 1.0)),
    };
    let a = render(|s, n| fill(s, n, Color::rgb(0.6, 0.6, 0.6), vec![duo, dots]));
    let b = render(|s, n| fill(s, n, Color::rgb(0.6, 0.6, 0.6), vec![dots, duo]));
    // Paper between dots: white when halftone runs last, toned when duotone does.
    assert!(
        near(px(&a, 30, 30), [255, 255, 255], 6),
        "{:?}",
        px(&a, 30, 30)
    );
    assert!(
        !near(px(&b, 30, 30), [255, 255, 255], 20),
        "{:?}",
        px(&b, 30, 30)
    );
}

#[test]
fn a_filtered_node_keeps_its_rounded_corners() {
    let image = render(|s, n| {
        s.world().insert(n, Radius(30.0));
        fill(s, n, Color::rgb(1.0, 0.0, 0.0), vec![Filter::grayscale()]);
    });
    assert!(
        near(px(&image, 2, 2), [13, 13, 13], 3),
        "corner is page: {:?}",
        px(&image, 2, 2)
    );
    assert!(near(px(&image, 50, 50), [54, 54, 54], 3));
}

#[test]
fn backdrop_filters_change_only_what_is_behind_the_panel() {
    let image = render(|s, n| {
        s.world().insert(n, Color::rgb(1.0, 0.0, 0.0));
        let panel = s.world().spawn((
            Layout {
                width: Size::Px(50.0),
                height: Size::Px(100.0),
                ..Layout::column()
            },
            Absolute {
                left: Some(50.0),
                top: Some(0.0),
                ..Absolute::default()
            },
            BackdropFilters::new([Filter::grayscale()]),
        ));
        set_parent(s.world(), panel, n);
    });
    assert!(
        near(px(&image, 25, 50), [255, 0, 0], 3),
        "outside: {:?}",
        px(&image, 25, 50)
    );
    assert!(
        near(px(&image, 75, 50), [54, 54, 54], 3),
        "behind: {:?}",
        px(&image, 75, 50)
    );
}

#[test]
fn dissolve_removes_a_share_of_pixels_matching_its_amount() {
    let covered = |amount: f32| {
        let image = render(|s, n| {
            s.world().insert(n, Color::rgb(1.0, 0.0, 0.0));
            if amount > 0.0 {
                s.world().insert(n, rndr_core::filter::Dissolve(amount));
            }
        });
        let mut red = 0;
        for y in 0..100 {
            for x in 0..100 {
                if px(&image, x, y)[0] > 120 {
                    red += 1;
                }
            }
        }
        red as f32 / 10_000.0
    };
    assert!(covered(0.0) > 0.99);
    let half = covered(0.5);
    assert!((0.35..=0.65).contains(&half), "about half left: {half}");
    assert!(covered(1.0) < 0.01, "gone");
}

/// A filtered ramp placed at x = 23: by layout, by a transform on its
/// parent, or by its own transform (as motion moves it). The pattern must
/// sit on the node the same way in all three.
fn moved(how: u8, filters: Vec<Filter>) -> RgbaImage {
    let mut sim = Sim::new();
    sim.world().insert_resource(Viewport::new(160.0, 120.0));
    let root = sim.world().spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
        PAGE,
    ));
    let parent = sim.world().spawn((
        Layout {
            width: Size::Px(120.0),
            height: Size::Px(110.0),
            ..Layout::column()
        },
        Absolute {
            left: Some(if how == 0 { 23.0 } else { 0.0 }),
            top: Some(3.0),
            ..Absolute::default()
        },
    ));
    set_parent(sim.world(), parent, root);
    let node = sim.world().spawn((Layout {
        width: Size::Px(100.0),
        height: Size::Px(100.0),
        ..Layout::column()
    },));
    set_parent(sim.world(), node, parent);
    ramp(&mut sim, node);
    sim.world().insert(node, Filters::new(filters));
    let shift = rndr_core::Transform {
        translate: [23.0, 0.0],
        ..rndr_core::Transform::IDENTITY
    };
    match how {
        1 => sim.world().insert(parent, shift),
        2 => sim.world().insert(node, shift),
        _ => {}
    }
    sim.update();
    let mut exporter = Exporter::new().expect("adapter");
    let frame = rndr_paint::frame(&mut sim.app);
    exporter
        .render_frame(Some(sim.world()), &frame, 160, 120, 1.0)
        .expect("render")
}

#[test]
fn patterns_stay_on_the_node_when_it_or_its_parent_moves() {
    for filters in [
        vec![Filter::pixelate(10.0)],
        vec![Filter::halftone(8.0)],
        vec![Filter::dither(2)],
    ] {
        let placed = moved(0, filters.clone());
        for how in [1, 2] {
            let image = moved(how, filters.clone());
            // Dot edges may differ by a little at a pixel or two.
            let off = (10..100u32)
                .flat_map(|y| (30..115u32).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    let (a, b) = (px(&placed, x, y), px(&image, x, y));
                    (0..3).any(|c| (a[c] - b[c]).abs() > 6)
                })
                .count();
            assert!(off <= 4, "{filters:?} moved by {how}: {off} pixels off");
        }
    }
}
