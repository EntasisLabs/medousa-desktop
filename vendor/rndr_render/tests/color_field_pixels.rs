//! `fx::ColorField` draws exact HSV per pixel, so a picker's colour under the
//! pointer is the colour it reports.

use rndr_core::{fx::ColorField, set_parent, Color, Layout, Sim, Size, Viewport};
use rndr_render::{ExportError, Exporter, RgbaImage};

fn render(field: ColorField, w: f32, h: f32) -> RgbaImage {
    let mut sim = Sim::new();
    let world = sim.world();
    world.insert_resource(Viewport::new(w, h));
    let root = world.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
        Color::rgb(0.5, 0.5, 0.5),
    ));
    let node = world.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
        Color::rgb(0.5, 0.5, 0.5),
        field,
    ));
    set_parent(world, node, root);
    sim.update();
    let mut exporter = match Exporter::new() {
        Ok(exporter) => exporter,
        Err(ExportError::NoAdapter) => panic!("no graphics adapter"),
        Err(err) => panic!("{err}"),
    };
    let frame = rndr_paint::frame(&mut sim.app);
    exporter
        .render_frame(Some(sim.world()), &frame, w as u32, h as u32, 1.0)
        .expect("render")
}

fn pixel(image: &RgbaImage, x: u32, y: u32) -> [i32; 3] {
    let i = ((y * image.width + x) * 4) as usize;
    [0, 1, 2].map(|c| i32::from(image.rgba[i + c]))
}

fn near(got: [i32; 3], want: [i32; 3], tol: i32) -> bool {
    got.iter().zip(want).all(|(g, w)| (g - w).abs() <= tol)
}

#[test]
fn the_square_spans_white_to_the_pure_hue_to_black() {
    let image = render(ColorField::SaturationValue { hue: 0.0 }, 100.0, 100.0);
    let white = pixel(&image, 0, 0);
    let red = pixel(&image, 99, 0);
    let black = pixel(&image, 50, 99);
    // One pixel in from each edge is within a step of the exact value.
    assert!(near(white, [255, 255, 255], 6), "white {white:?}");
    assert!(near(red, [255, 0, 0], 6), "red {red:?}");
    assert!(near(black, [0, 0, 0], 6), "black {black:?}");
    // The centre is sRGB HSV (0, 0.5, 0.5): #804040, not a linear-light blend.
    let mid = pixel(&image, 50, 50);
    assert!(near(mid, [128, 64, 64], 6), "mid {mid:?}");
}

#[test]
fn the_hue_strip_runs_red_through_cyan_back_to_red() {
    let image = render(ColorField::Hue, 360.0, 20.0);
    assert!(near(pixel(&image, 120, 10), [0, 255, 0], 10), "green");
    assert!(near(pixel(&image, 180, 10), [0, 255, 255], 10), "cyan");
    assert!(near(pixel(&image, 240, 10), [0, 0, 255], 10), "blue");
}
