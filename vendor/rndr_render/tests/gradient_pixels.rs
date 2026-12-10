//! Offscreen checks for gradients over paths: linear and radial fills,
//! a stroke shaded along its length, fades to transparent, and hard stops.

use rndr_core::{Color, GradientStop, Rect, World};
use rndr_paint::{Canvas, FillRule, Path, PathGradient, Stroke};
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

fn rect(x: f32, y: f32, w: f32, h: f32) -> Path {
    Path::polygon(&[[x, y], [x + w, y], [x + w, y + h], [x, y + h]])
}

fn stop(offset: f32, color: Color) -> GradientStop {
    GradientStop::new(offset, color)
}

const RED: Color = Color::rgb(1.0, 0.0, 0.0);
const GREEN: Color = Color::rgb(0.0, 1.0, 0.0);
const BLUE: Color = Color::rgb(0.0, 0.0, 1.0);

#[test]
fn a_linear_gradient_runs_through_each_stop_and_holds_its_ends() {
    let mut canvas = Canvas::new();
    canvas.fill(rect(0.0, 0.0, 160.0, 40.0), Color::BLACK, FillRule::NonZero);
    // From 20 to 140: the ends hold their colors beyond the line.
    canvas.fill_gradient(
        rect(0.0, 0.0, 160.0, 40.0),
        PathGradient::linear(
            [20.0, 0.0],
            [140.0, 0.0],
            vec![stop(0.0, RED), stop(0.5, GREEN), stop(1.0, BLUE)],
        ),
        FillRule::NonZero,
    );
    let image = render(canvas, 160.0, 40.0);
    let left = pixel(&image, 4, 20);
    assert!(left[0] > 250 && left[1] < 5 && left[2] < 5, "{left:?}");
    // Blended in linear light, as quad gradients are: half a pixel past
    // the stop already shows a little blue.
    let middle = pixel(&image, 80, 20);
    assert!(
        middle[1] > 245 && middle[0] < 10 && middle[2] < 40,
        "{middle:?}"
    );
    let right = pixel(&image, 156, 20);
    assert!(right[2] > 250 && right[0] < 5 && right[1] < 5, "{right:?}");
    // Between red and green: both, and no blue.
    let between = pixel(&image, 50, 20);
    assert!(
        between[0] > 100 && between[1] > 100 && between[2] < 10,
        "{between:?}"
    );
}

#[test]
fn a_radial_gradient_fades_out_from_its_centre() {
    let mut canvas = Canvas::new();
    canvas.fill(
        rect(0.0, 0.0, 120.0, 120.0),
        Color::BLACK,
        FillRule::NonZero,
    );
    canvas.fill_gradient(
        Path::ellipse([60.0, 60.0], [50.0, 50.0]),
        PathGradient::radial(
            [60.0, 60.0],
            40.0,
            vec![
                stop(0.0, Color::WHITE),
                stop(1.0, Color::rgba(1.0, 1.0, 1.0, 0.0)),
            ],
        ),
        FillRule::NonZero,
    );
    let image = render(canvas, 120.0, 120.0);
    let centre = pixel(&image, 60, 60)[0];
    let half = pixel(&image, 80, 60)[0];
    let rim = pixel(&image, 98, 60)[0];
    let past = pixel(&image, 104, 60)[0];
    assert!(centre > 245, "{centre}");
    assert!(half > 120 && half < 240, "{half}");
    assert!(rim < 80 && rim < half, "{rim}");
    assert!(past < 3, "{past}");
    // The same either side: pixel centres 80.5 and 39.5 are both 20.5 out.
    let left = pixel(&image, 39, 60)[0];
    assert!(left.abs_diff(half) <= 2, "{left} {half}");
}

#[test]
fn a_stroke_is_shaded_along_its_length() {
    let mut canvas = Canvas::new();
    canvas.fill(rect(0.0, 0.0, 120.0, 30.0), Color::BLACK, FillRule::NonZero);
    canvas.stroke_gradient(
        Path::line([10.0, 15.0], [110.0, 15.0]),
        PathGradient::linear(
            [10.0, 0.0],
            [110.0, 0.0],
            vec![stop(0.0, RED), stop(1.0, BLUE)],
        ),
        Stroke::solid(10.0),
    );
    let image = render(canvas, 120.0, 30.0);
    let start = pixel(&image, 12, 15);
    let end = pixel(&image, 108, 15);
    assert!(start[0] > 230 && start[2] < 70, "{start:?}");
    assert!(end[2] > 230 && end[0] < 70, "{end:?}");
    let middle = pixel(&image, 60, 15);
    assert!(middle[0] > 120 && middle[2] > 120, "{middle:?}");
    // Nothing outside the stroke.
    assert_eq!(pixel(&image, 60, 3)[..3], [0, 0, 0]);
}

#[test]
fn fading_to_transparent_keeps_the_hue_and_hard_stops_stay_hard() {
    let mut canvas = Canvas::new();
    canvas.fill(rect(0.0, 0.0, 100.0, 40.0), Color::WHITE, FillRule::NonZero);
    // A stop fading to transparent black would darken the middle; it
    // blends premultiplied, so it only lightens toward the white beneath.
    canvas.fill_gradient(
        rect(0.0, 0.0, 100.0, 20.0),
        PathGradient::linear(
            [0.0, 0.0],
            [100.0, 0.0],
            vec![stop(0.0, RED), stop(1.0, Color::rgba(0.0, 0.0, 0.0, 0.0))],
        ),
        FillRule::NonZero,
    );
    canvas.fill_gradient(
        rect(0.0, 20.0, 100.0, 20.0),
        PathGradient::linear(
            [0.0, 0.0],
            [100.0, 0.0],
            vec![
                stop(0.0, RED),
                stop(0.5, RED),
                stop(0.5, BLUE),
                stop(1.0, BLUE),
            ],
        ),
        FillRule::NonZero,
    );
    let image = render(canvas, 100.0, 40.0);
    let middle = pixel(&image, 50, 10);
    assert!(middle[0] > 250, "red stays red as it fades: {middle:?}");
    assert!(middle[1] > 60 && middle[1] == middle[2], "{middle:?}");
    let before = pixel(&image, 48, 30);
    let after = pixel(&image, 52, 30);
    assert_eq!(before[..3], [255, 0, 0]);
    assert_eq!(after[..3], [0, 0, 255]);
}
