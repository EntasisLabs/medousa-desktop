//! Translucent paint blends its alpha once, whichever pipeline draws it.
//!
//! Quads blend straight into the frame. Paths render into an offscreen target
//! first, which holds premultiplied color, so its composite must not apply
//! alpha a second time.

use rndr_core::{set_parent, Color, Layout, Sim, Size, SurfaceSlot, Viewport, World};
use rndr_paint::{Canvas, CanvasPainter, CanvasRegistry, FillRule, Path};
use rndr_render::{ExportError, Exporter, RgbaImage};

const PAGE: Color = Color::rgb(0.12, 0.13, 0.16);
const INK: Color = Color::rgba(0.55, 0.70, 1.0, 0.45);

struct Ink;
impl CanvasPainter for Ink {
    fn paint(&self, _: &World, c: &mut Canvas) {
        c.fill(
            Path::polygon(&[[70.0, 10.0], [110.0, 10.0], [110.0, 50.0], [70.0, 50.0]]),
            INK,
            FillRule::NonZero,
        );
    }
}

fn render() -> RgbaImage {
    let mut sim = Sim::new();
    let w = sim.world();
    w.insert_resource(Viewport::new(120.0, 60.0));
    let mut registry = CanvasRegistry::new();
    registry.insert(1, Ink);
    w.insert_resource(registry);
    let root = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Fill,
            gap: 20.0,
            padding: 10.0,
            ..Layout::row()
        },
        PAGE,
    ));
    let quad = w.spawn((
        Layout {
            width: Size::Px(40.0),
            height: Size::Px(40.0),
            ..Layout::column()
        },
        INK,
    ));
    set_parent(w, quad, root);
    let slot = w.spawn((
        Layout {
            width: Size::Px(40.0),
            height: Size::Px(40.0),
            ..Layout::column()
        },
        SurfaceSlot { id: 1 },
    ));
    set_parent(w, slot, root);
    sim.update();
    let mut exporter = match Exporter::new() {
        Ok(exporter) => exporter,
        Err(ExportError::NoAdapter) => panic!("no graphics adapter"),
        Err(err) => panic!("{err}"),
    };
    let frame = rndr_paint::frame(&mut sim.app);
    exporter
        .render_frame(Some(sim.world()), &frame, 120, 60, 1.0)
        .expect("render")
}

fn pixel(image: &RgbaImage, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * image.width + x) * 4) as usize;
    image.rgba[i..i + 4].try_into().unwrap()
}

#[test]
fn a_translucent_path_matches_a_translucent_quad() {
    let image = render();
    let quad = pixel(&image, 30, 30);
    let path = pixel(&image, 90, 30);
    let page = pixel(&image, 60, 55);
    assert_ne!(quad, page, "the quad drew");
    for i in 0..3 {
        assert!(
            (quad[i] as i32 - path[i] as i32).abs() <= 2,
            "quad {quad:?} and path {path:?} differ on channel {i}"
        );
    }
}
