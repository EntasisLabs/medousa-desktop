//! Content translated into view by a [`rndr_core::Transform`] draws, even
//! when its layout position is outside its parent's clip or the window.
//!
//! A one-line window shows a ten-line column of coloured lines translated up
//! to line 7. Layout must not clip the lines in untransformed space, and the
//! renderer must keep the layer's local content beyond the window edge until
//! the transform brings it back.

use rndr_core::motion::{self, Prop};
use rndr_core::{set_parent, Color, Layout, Sim, Size, Viewport};
use rndr_render::{ExportError, Exporter, RgbaImage};

const LINE: f32 = 36.0;
const WIDTH: u32 = 120;
const PAGE: Color = Color::rgb(0.0, 0.0, 0.0);

fn shade(line: usize) -> Color {
    let t = line as f32 / 9.0;
    Color::rgb(t, 1.0 - t, 0.5)
}

fn render(height: u32, shown: usize) -> RgbaImage {
    let mut sim = Sim::new();
    let w = sim.world();
    w.insert_resource(Viewport::new(WIDTH as f32, height as f32));
    let root = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            ..Layout::column()
        },
        PAGE,
    ));
    let window = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Px(LINE),
        ..Layout::column()
    },));
    set_parent(w, window, root);
    let column = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Hug,
        ..Layout::column()
    },));
    set_parent(w, column, window);
    for line in 0..10 {
        let row = w.spawn((
            Layout {
                width: Size::Fill,
                height: Size::Px(LINE),
                ..Layout::column()
            },
            shade(line),
        ));
        set_parent(w, row, column);
    }
    motion::set(w, column, Prop::Y, -(shown as f32) * LINE);
    sim.update();
    sim.update();
    let mut exporter = match Exporter::new() {
        Ok(exporter) => exporter,
        Err(ExportError::NoAdapter) => panic!("no graphics adapter"),
        Err(err) => panic!("{err}"),
    };
    let frame = rndr_paint::frame(&mut sim.app);
    exporter
        .render_frame(Some(sim.world()), &frame, WIDTH, height, 1.0)
        .expect("render")
}

fn pixel(image: &RgbaImage, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * image.width + x) * 4) as usize;
    image.rgba[i..i + 4].try_into().unwrap()
}

fn close(got: [u8; 4], want: Color) -> bool {
    let want = [want.r, want.g, want.b].map(|c| (c * 255.0).round() as i32);
    (0..3).all(|i| (got[i] as i32 - want[i]).abs() <= 3)
}

fn assert_shows(image: &RgbaImage, shown: usize) {
    let mid = (LINE * 0.5) as u32;
    let got = pixel(image, WIDTH / 2, mid);
    assert!(
        close(got, shade(shown)),
        "the window shows {got:?}, not line {shown} ({:?})",
        shade(shown)
    );
    // The rest of the column stays inside the one-line window.
    let below = pixel(image, WIDTH / 2, LINE as u32 + mid);
    assert!(close(below, PAGE), "below the window drew {below:?}");
}

#[test]
fn a_line_translated_in_from_outside_its_parent_draws() {
    // Line 7's layout position (252pt) is inside the 360pt window but
    // outside its one-line parent.
    let image = render(360, 7);
    assert_shows(&image, 7);
}

#[test]
fn a_line_translated_in_from_past_the_window_edge_draws() {
    // Line 7's layout position is below the 120pt window.
    let image = render(120, 7);
    assert_shows(&image, 7);
}

#[test]
fn the_untranslated_column_shows_its_first_line() {
    let image = render(120, 0);
    assert_shows(&image, 0);
}
