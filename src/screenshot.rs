//! Explicit local export of the current RNDR frame, not an OS screen grab.
use rndr_core::{Viewport, World};
use rndr_paint::Frame;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Preset {
    Native,
    Higher,
    Double,
}
impl Preset {
    pub const ALL: [Self; 3] = [Self::Native, Self::Higher, Self::Double];
    pub fn title(self) -> &'static str {
        match self {
            Self::Native => "Native resolution",
            Self::Higher => "1.5× native resolution",
            Self::Double => "2× native resolution",
        }
    }
    fn multiplier(self) -> f32 {
        match self {
            Self::Native => 1.,
            Self::Higher => 1.5,
            Self::Double => 2.,
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Size {
    pub width: u32,
    pub height: u32,
    scale: f32,
}

// Use a tighter pixel budget than RNDR’s hard limit for interactive exports.
const MAX_PIXELS: u64 = 20_000_000;

// Reject instead of silently reducing quality.
fn dimensions(viewport: Viewport, preset: Preset) -> Result<Size, String> {
    let scale = viewport.pixels_per_point() * preset.multiplier();
    let width = (viewport.width * scale).round();
    let height = (viewport.height * scale).round();
    if !width.is_finite() || !height.is_finite() || width < 1. || height < 1. {
        return Err("Window has no capturable size".into());
    }
    if width > rndr_render::EXPORT_MAX_SIDE as f32
        || height > rndr_render::EXPORT_MAX_SIDE as f32
        || width as u64 * height as u64 > MAX_PIXELS
    {
        return Err(format!(
            "{width:.0} × {height:.0} px · exceeds export limit"
        ));
    }
    Ok(Size {
        width: width as u32,
        height: height as u32,
        scale,
    })
}

pub(super) fn size(world: &World, preset: Preset) -> Result<Size, String> {
    dimensions(
        *world
            .resource::<Viewport>()
            .ok_or("Window size unavailable")?,
        preset,
    )
}

fn capture(world: &World, frame: &Frame, preset: Preset) -> Result<rndr_render::RgbaImage, String> {
    if crate::browser::native_page_visible(world)
        || crate::artifact_preview::native_page_visible(world)
    {
        return Err("Native web content cannot be included in an RNDR screenshot. Switch to a rendered app view first.".into());
    }
    let size = size(world, preset)?;
    rndr_render::render_frame_rgba(Some(world), frame, size.width, size.height, size.scale)
        .map_err(|error| error.to_string())
}

type CaptureResult = Result<rndr_render::RgbaImage, String>;
#[derive(Default)]
struct Pending(std::sync::Mutex<Option<CaptureResult>>);

pub(super) fn request(world: &mut World, preset: Preset) {
    // The command palette has already closed. Capture after this update's layout
    // and paint, before opening any save dialog or changing the app's content.
    world.insert_resource(Pending::default());
    world.insert_resource(rndr_render::NextPaint::new(move |world, frame| {
        let result = capture(world, frame, preset);
        if let Some(pending) = world.resource::<Pending>() {
            *pending.0.lock().unwrap() = Some(result);
            rndr_core::frame_wake(world).wake();
        }
    }));
}

fn take_result(world: &World) -> Option<CaptureResult> {
    world.resource::<Pending>()?.0.lock().unwrap().take()
}

// On the next update, the clean window has already been presented. Keep the
// modal native dialog and PNG encoding outside the renderer's paint boundary.
pub(super) fn update(world: &mut World) {
    let Some(result) = take_result(world) else {
        return;
    };
    match result.and_then(save) {
        Ok(Some(message)) => message_dialog("Screenshot saved", &message, rfd::MessageLevel::Info),
        Ok(None) => {} // cancelled
        Err(error) => message_dialog("Screenshot failed", &error, rfd::MessageLevel::Error),
    }
}

#[cfg(test)]
pub(super) fn test_result(world: &World) -> Option<CaptureResult> {
    take_result(world)
}

fn save(image: rndr_render::RgbaImage) -> Result<Option<String>, String> {
    let name = format!(
        "Medousa-{}-{}x{}.png",
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        image.width,
        image.height
    );
    let Some(path) = rfd::FileDialog::new()
        .set_title("Save app screenshot")
        .add_filter("PNG image", &["png"])
        .set_file_name(name)
        .save_file()
    else {
        return Ok(None);
    };
    // Keep the chosen path (including an explicit extension); the filter and
    // default filename advertise PNG, and the bytes are always PNG.
    let bytes = rndr_render::encode_png(&image).map_err(|error| error.to_string())?;
    std::fs::write(&path, bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(Some(format!(
        "{} × {} px\n{}",
        image.width,
        image.height,
        path.display()
    )))
}

fn message_dialog(title: &str, description: &str, level: rfd::MessageLevel) {
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(description)
        .set_level(level)
        .show();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn screenshot_dimensions() {
        let viewport = Viewport {
            scale: 2.,
            ..Viewport::new(1200., 850.)
        };
        for (preset, expected) in
            Preset::ALL
                .into_iter()
                .zip([(2400, 1700), (3600, 2550), (4800, 3400)])
        {
            let actual = dimensions(viewport, preset).unwrap();
            assert_eq!((actual.width, actual.height), expected);
        }
        assert!(dimensions(Viewport::new(9000., 2.), Preset::Native).is_err());
        assert!(dimensions(Viewport::new(6000., 6000.), Preset::Native).is_err());
        assert!(dimensions(Viewport::new(f32::NAN, 50.), Preset::Native).is_err());
        assert!(dimensions(Viewport::new(0., 50.), Preset::Native).is_err());
    }
}
