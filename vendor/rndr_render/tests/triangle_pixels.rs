//! Offscreen checks for triangles shaded from a colour at each corner: each
//! corner keeps its colour, faces that share corners shade smoothly across
//! their edge, and a corner fading out keeps its hue.

use rndr_core::{Color, Rect, World};
use rndr_paint::{Canvas, FillRule, Path};
use rndr_render::{ExportError, Exporter, RgbaImage};

fn render(canvas: Canvas, w: f32, h: f32) -> RgbaImage {
    let mut exporter = match Exporter::new() {
        Ok(exporter) => exporter,
        Err(ExportError::NoAdapter) => panic!("no graphics adapter"),
        Err(err) => panic!("{err}"),
    };
    exporter
        .render_scene(
            &World::new(),
            &canvas.into_scene(),
            Rect {
                x: 0.0,
                y: 0.0,
                w,
                h,
            },
            1.0,
        )
        .unwrap_or_else(|err| panic!("{err}"))
}

fn pixel(image: &RgbaImage, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * image.width + x) * 4) as usize;
    image.rgba[i..i + 4].try_into().unwrap()
}

fn backdrop(canvas: &mut Canvas, color: Color, w: f32, h: f32) {
    canvas.fill(
        Path::polygon(&[[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]),
        color,
        FillRule::NonZero,
    );
}

const RED: Color = Color::rgb(1.0, 0.0, 0.0);
const GREEN: Color = Color::rgb(0.0, 1.0, 0.0);
const BLUE: Color = Color::rgb(0.0, 0.0, 1.0);

#[test]
fn each_corner_keeps_its_colour_and_the_middle_takes_all_three() {
    let mut canvas = Canvas::new();
    backdrop(&mut canvas, Color::BLACK, 120.0, 120.0);
    canvas.triangles(
        &[[10.0, 110.0], [110.0, 110.0], [60.0, 10.0]],
        &[RED, GREEN, BLUE],
        &[0, 1, 2],
    );
    let image = render(canvas, 120.0, 120.0);
    let red = pixel(&image, 16, 106);
    let green = pixel(&image, 103, 106);
    let blue = pixel(&image, 60, 18);
    assert!(red[0] > 220 && red[1] < 90 && red[2] < 90, "{red:?}");
    assert!(
        green[1] > 220 && green[0] < 90 && green[2] < 90,
        "{green:?}"
    );
    assert!(blue[2] > 220 && blue[0] < 90 && blue[1] < 90, "{blue:?}");
    let middle = pixel(&image, 60, 77);
    assert!(
        middle[..3].iter().all(|c| *c > 100 && *c < 200),
        "{middle:?}"
    );
    // Outside the triangle, only the backdrop.
    assert_eq!(pixel(&image, 15, 20)[..3], [0, 0, 0]);
}

#[test]
fn faces_that_share_corners_shade_smoothly_across_their_edge() {
    let mut canvas = Canvas::new();
    backdrop(&mut canvas, Color::BLACK, 100.0, 100.0);
    // A square of two triangles, red on the left and blue on the right,
    // split along a diagonal the shading must not show.
    canvas.triangles(
        &[[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
        &[RED, BLUE, BLUE, RED],
        &[0, 1, 2, 0, 2, 3],
    );
    let image = render(canvas, 100.0, 100.0);
    for y in [10, 50, 90] {
        let row: Vec<[u8; 4]> = (0..100).map(|x| pixel(&image, x, y)).collect();
        // Red only falls and blue only rises, left to right.
        for pair in row.windows(2) {
            assert!(pair[1][0] <= pair[0][0], "row {y}: {pair:?}");
            assert!(pair[1][2] >= pair[0][2], "row {y}: {pair:?}");
        }
        // The same at every height: the diagonal leaves no trace.
        assert!(row[50][0].abs_diff(pixel(&image, 50, 50)[0]) <= 1);
    }
}

#[test]
fn a_corner_fading_out_keeps_its_hue() {
    let mut canvas = Canvas::new();
    backdrop(&mut canvas, Color::WHITE, 100.0, 40.0);
    let clear = Color::rgba(0.0, 0.0, 0.0, 0.0);
    canvas.triangles(
        &[[0.0, 0.0], [100.0, 0.0], [100.0, 40.0], [0.0, 40.0]],
        &[RED, clear, clear, RED],
        &[0, 1, 2, 0, 2, 3],
    );
    let image = render(canvas, 100.0, 40.0);
    // Fading premultiplied, red only lightens toward the white beneath
    // rather than darkening through the transparent black.
    let middle = pixel(&image, 50, 20);
    assert!(middle[0] > 250, "{middle:?}");
    assert!(middle[1] > 60 && middle[1] == middle[2], "{middle:?}");
}
