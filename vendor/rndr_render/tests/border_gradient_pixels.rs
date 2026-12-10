//! Pixels for gradient borders: linear and conic rings, dashes, spin.

use rndr_core::{
    set_parent, App, Border, BorderGradient, BorderSides, Color, Entity, Gradient, GradientStop,
    Layout, ManualClock, Radius, Rect, Size, Viewport,
};
use rndr_render::{ExportError, Exporter, RgbaImage};

fn boxed(app: &mut App, w: f32, h: f32, color: Color, gap: f32) -> Entity {
    app.world_mut().spawn((
        Layout {
            width: Size::Px(w),
            height: Size::Px(h),
            gap,
            padding: 10.0,
            ..Layout::row()
        },
        color,
    ))
}

fn pixel(image: &RgbaImage, x: u32, y: u32) -> [u8; 4] {
    let index = ((y * image.width + x) * 4) as usize;
    image.rgba[index..index + 4].try_into().unwrap()
}

fn export(app: &mut App, w: u32, h: u32) -> RgbaImage {
    let frame = rndr_paint::frame(app);
    let mut exporter = match Exporter::new() {
        Ok(exporter) => exporter,
        Err(ExportError::NoAdapter) => panic!("no graphics adapter"),
        Err(err) => panic!("{err}"),
    };
    exporter
        .render_frame(Some(app.world()), &frame, w, h, 1.0)
        .expect("render")
}

const RED: Color = Color::rgb(1.0, 0.0, 0.0);
const BLUE: Color = Color::rgb(0.0, 0.0, 1.0);
const WHITE: Color = Color::rgb(1.0, 1.0, 1.0);

/// Three 60x60 tiles on white, 10 points apart, starting at x 10.
fn scene() -> (App, Vec<Entity>) {
    let mut app = App::new();
    app.world_mut().insert_resource(Viewport::new(220.0, 80.0));
    let root = boxed(&mut app, 220.0, 80.0, WHITE, 10.0);
    let tiles = (0..3)
        .map(|_| {
            let tile = boxed(&mut app, 60.0, 60.0, WHITE, 0.0);
            set_parent(app.world_mut(), tile, root);
            tile
        })
        .collect();
    (app, tiles)
}

#[test]
fn gradient_borders_paint_only_the_ring_with_the_gradient() {
    let (mut app, tiles) = scene();
    let world = app.world_mut();
    // x 10..70: 6 point border, red at the top to blue at the bottom.
    world.insert(
        tiles[0],
        Border {
            color: Color::rgb(0.0, 1.0, 0.0),
            width: 6.0,
        },
    );
    world.insert(tiles[0], Radius(12.0));
    world.insert(tiles[0], BorderGradient::new(Gradient::vertical(RED, BLUE)));
    // x 80..140: a conic sweep, red at 12 o'clock and blue at 6.
    world.insert(
        tiles[1],
        BorderSides::uniform(Color::rgb(0.0, 1.0, 0.0), 6.0),
    );
    world.insert(
        tiles[1],
        BorderGradient::new(Gradient::Conic {
            center: [0.5, 0.5],
            angle: 0.0,
            stops: vec![
                GradientStop::new(0.0, RED),
                GradientStop::new(0.5, BLUE),
                GradientStop::new(1.0, RED),
            ],
        }),
    );
    // x 150..210: dashed, 8 on 8 off along the top edge.
    world.insert(
        tiles[2],
        BorderSides::uniform(Color::rgb(0.0, 1.0, 0.0), 4.0).dashed(8.0, 8.0),
    );
    world.insert(tiles[2], BorderGradient::new(Gradient::vertical(RED, BLUE)));
    let image = export(&mut app, 220, 80);

    let top = pixel(&image, 40, 12);
    let bottom = pixel(&image, 40, 67);
    assert!(
        top[0] > 200 && top[2] < 60 && top[1] < 40,
        "top edge is red: {top:?}"
    );
    assert!(
        bottom[2] > 200 && bottom[0] < 60,
        "bottom edge is blue: {bottom:?}"
    );
    assert_eq!(
        pixel(&image, 40, 40),
        [255, 255, 255, 255],
        "inside is the fill"
    );
    let corner = pixel(&image, 11, 11);
    assert!(
        corner[0] > 240 && corner[2] > 240,
        "rounded corner stays clear: {corner:?}"
    );

    let noon = pixel(&image, 110, 12);
    let six = pixel(&image, 110, 67);
    let three = pixel(&image, 137, 40);
    assert!(noon[0] > 200 && noon[2] < 60, "{noon:?}");
    assert!(six[2] > 200 && six[0] < 60, "{six:?}");
    assert!(
        three[0] > 60 && three[2] > 60,
        "halfway between at 3 o'clock: {three:?}"
    );
    assert!(
        (0..220)
            .all(|x| (0..80).all(|y| pixel(&image, x, y)[1] < 250 || pixel(&image, x, y)[0] > 200)),
        "the solid green border colour is not painted"
    );

    let dash = pixel(&image, 154, 11);
    let gap = pixel(&image, 162, 11);
    assert!(dash[0] > 200 && dash[2] < 80, "dash: {dash:?}");
    assert_eq!(gap, [255, 255, 255, 255], "gap");
}

#[test]
fn a_spinning_gradient_border_turns_with_time_unless_motion_is_reduced() {
    let (mut app, tiles) = scene();
    let clock = std::sync::Arc::new(ManualClock::new());
    app.set_clock(clock.clone());
    let world = app.world_mut();
    world.insert(tiles[0], BorderSides::uniform(WHITE, 6.0));
    world.insert(
        tiles[0],
        BorderGradient::new(Gradient::vertical(RED, BLUE)).spinning(4.0),
    );
    let before = export(&mut app, 220, 80);
    assert!(pixel(&before, 40, 12)[0] > 200, "red on top at t=0");
    assert!(
        rndr_core::effects_animating(app.world()),
        "keeps frames coming"
    );
    clock.advance(std::time::Duration::from_secs(2));
    let half = export(&mut app, 220, 80);
    let top = pixel(&half, 40, 12);
    assert!(
        top[2] > 200 && top[0] < 60,
        "half a turn puts blue on top: {top:?}"
    );

    app.world_mut()
        .insert_resource(rndr_core::motion::MotionSettings {
            reduced_motion: true,
            time_scale: 1.0,
        });
    let still = export(&mut app, 220, 80);
    assert!(
        pixel(&still, 40, 12)[0] > 200,
        "reduced motion holds the start"
    );
    assert!(!rndr_core::effects_animating(app.world()));
}

/// Distance from a pixel's centre to the edge of a pill, negative inside.
fn pill_distance(px: f32, py: f32, r: Rect) -> f32 {
    let radius = r.h * 0.5;
    let x = px.clamp(r.x + radius, r.x + r.w - radius);
    (px - x).hypot(py - (r.y + radius)) - radius
}

#[test]
fn a_fill_stays_inside_its_border_around_a_curve() {
    let mut app = App::new();
    app.world_mut().insert_resource(Viewport::new(66.0, 44.0));
    let root = boxed(&mut app, 66.0, 44.0, Color::rgb(0.0, 0.0, 0.0), 0.0);
    let pill = boxed(&mut app, 46.0, 24.0, RED, 0.0);
    set_parent(app.world_mut(), pill, root);
    app.world_mut().insert(pill, Radius(12.0));
    let border = Border {
        color: BLUE,
        width: 1.0,
    };
    app.world_mut().insert(pill, border);
    let image = export(&mut app, 66, 44);
    let r = *app.world().get::<Rect>(pill).unwrap();
    let mut seen = 0;
    for y in 0..44 {
        for x in 0..66 {
            let d = pill_distance(x as f32 + 0.5, y as f32 + 0.5, r);
            // Past the edge, only the border's own soft rim may show.
            if d > 0.0 {
                let [red, _, blue, _] = pixel(&image, x, y);
                assert!(red < 8, "{red} {blue} at {x},{y}, {d} from the edge");
                seen += u32::from(blue > 60);
            }
        }
    }
    assert!(seen > 20, "the border shows: {seen}");
}
