//! Explicit local export of the current RNDR frame, not an OS screen grab.
use rndr_core::{Viewport, World};
use rndr_paint::Frame;
use std::path::PathBuf;
use std::sync::{Mutex, mpsc};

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
// A single save flow owns the captured image until its dialog/feedback finishes.
enum ExportState {
    Idle,
    Capturing(Mutex<Option<CaptureResult>>),
    Exporting(Mutex<mpsc::Receiver<()>>),
}

pub(super) fn request(world: &mut World, preset: Preset) {
    if !matches!(
        world.resource::<ExportState>(),
        None | Some(ExportState::Idle)
    ) {
        return;
    }
    // The command palette has already closed. Capture after this update's layout
    // and paint, before opening any save dialog or changing the app's content.
    world.insert_resource(ExportState::Capturing(Mutex::new(None)));
    world.insert_resource(rndr_render::NextPaint::new(move |world, frame| {
        let result = capture(world, frame, preset);
        if let Some(ExportState::Capturing(pending)) = world.resource::<ExportState>() {
            *pending.lock().unwrap() = Some(result);
            rndr_core::frame_wake(world).wake();
        }
    }));
}

fn take_result(world: &World) -> Option<CaptureResult> {
    match world.resource::<ExportState>()? {
        ExportState::Capturing(pending) => pending.lock().unwrap().take(),
        _ => None,
    }
}

// On the next update, the clean window has already been presented. This
// still runs inside winit's event handler: never wait for a native modal here.
pub(super) fn update(world: &mut World) {
    update_with(world, start_export);
}

fn update_with(
    world: &mut World,
    start: impl FnOnce(CaptureResult, mpsc::Sender<()>, std::sync::Arc<dyn rndr_core::Wake>),
) {
    if let Some(ExportState::Exporting(exporting)) = world.resource::<ExportState>() {
        if matches!(
            exporting.lock().unwrap().try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ) {
            return;
        }
        world.insert_resource(ExportState::Idle);
    }
    let Some(result) = take_result(world) else {
        return;
    };
    let wake = rndr_core::frame_wake(world);
    let (done, finished) = mpsc::channel();
    world.insert_resource(ExportState::Exporting(Mutex::new(finished)));
    start(result, done, wake);
}

fn start_export(
    result: CaptureResult,
    done: mpsc::Sender<()>,
    wake: std::sync::Arc<dyn rndr_core::Wake>,
) {
    // On macOS create the sheet on the main thread, but only through AppKit's
    // completion-handler API. The worker waits for the chosen path, not winit.
    #[cfg(target_os = "macos")]
    let path = result
        .as_ref()
        .ok()
        .map(|image| mac_save_panel(&filename(image)));
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("screenshot export runtime");
        runtime.block_on(async move {
            let outcome = match result {
                Ok(image) => {
                    #[cfg(target_os = "macos")]
                    let chosen = path
                        .expect("save panel result")
                        .await
                        .unwrap_or_else(|_| Err("Save panel closed unexpectedly".into()));
                    #[cfg(not(target_os = "macos"))]
                    let chosen = Ok(rfd::AsyncFileDialog::new()
                        .set_title("Save app screenshot")
                        .add_filter("PNG image", &["png"])
                        .set_file_name(filename(&image))
                        .save_file()
                        .await
                        .map(|file| file.path().to_path_buf()));
                    chosen.and_then(|path| save(image, path))
                }
                Err(error) => Err(error),
            };
            match outcome {
                Ok(Some(message)) => {
                    message_dialog("Screenshot saved", &message, rfd::MessageLevel::Info).await
                }
                Ok(None) => {} // cancelled
                Err(error) => {
                    message_dialog("Screenshot failed", &error, rfd::MessageLevel::Error).await
                }
            }
        });
        let _ = done.send(());
        wake.wake();
    });
}

#[cfg(test)]
pub(super) fn test_result(world: &World) -> Option<CaptureResult> {
    take_result(world)
}

fn filename(image: &rndr_render::RgbaImage) -> String {
    format!(
        "Medousa-{}-{}x{}.png",
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        image.width,
        image.height
    )
}

#[cfg(target_os = "macos")]
fn mac_save_panel(name: &str) -> tokio::sync::oneshot::Receiver<Result<Option<PathBuf>, String>> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSModalResponseCancel, NSModalResponseOK, NSSavePanel};
    use objc2_foundation::{NSArray, NSString};
    use std::cell::RefCell;

    let (tx, rx) = tokio::sync::oneshot::channel();
    let Some(mtm) = MainThreadMarker::new() else {
        let _ = tx.send(Err("Save panel requires the main thread".into()));
        return rx;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(window) = app.mainWindow().or_else(|| app.keyWindow()) else {
        // Unlike rfd's async API, never fall back to runModal without a parent.
        let _ = tx.send(Err("No app window available for the save panel".into()));
        return rx;
    };
    let panel = NSSavePanel::savePanel(mtm);
    panel.setTitle(Some(&NSString::from_str("Save app screenshot")));
    panel.setNameFieldStringValue(&NSString::from_str(name));
    panel.setCanCreateDirectories(true);
    panel.setExtensionHidden(false);
    #[allow(deprecated)] // Same extension filter as rfd; supports older macOS.
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[NSString::from_str(
        "png",
    )])));
    panel.setAllowsOtherFileTypes(true);
    let completion_panel = panel.clone();
    let tx = RefCell::new(Some(tx));
    let completion = block2::RcBlock::new(move |response| {
        let result = if response == NSModalResponseOK {
            completion_panel
                .URL()
                .and_then(|url| url.to_file_path())
                .map(Some)
                .ok_or_else(|| "Save panel returned no file path".into())
        } else if response == NSModalResponseCancel {
            Ok(None)
        } else {
            Err("Could not display the save panel".into())
        };
        // AppKit may still have the sheet on screen during completion.
        completion_panel.orderOut(None);
        if let Some(tx) = tx.borrow_mut().take() {
            let _ = tx.send(result);
        }
    });
    panel.beginSheetModalForWindow_completionHandler(&window, &completion);
    rx
}

fn save(image: rndr_render::RgbaImage, path: Option<PathBuf>) -> Result<Option<String>, String> {
    let Some(path) = path else {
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

async fn message_dialog(title: &str, description: &str, level: rfd::MessageLevel) {
    // Unparented async messages on macOS use CFUserNotification on a worker,
    // not an AppKit modal loop on winit's event thread.
    rfd::AsyncMessageDialog::new()
        .set_title(title)
        .set_description(description)
        .set_level(level)
        .show()
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> rndr_render::RgbaImage {
        rndr_render::RgbaImage {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 128, 255, 128],
        }
    }

    #[test]
    fn screenshot_update_returns_while_export_is_pending() {
        let mut app = rndr_core::App::new();
        let world = app.world_mut();
        world.insert_resource(ExportState::Capturing(Mutex::new(Some(Ok(sample())))));
        let mut completion = None;
        update_with(world, |result, done, _| {
            assert_eq!(result.unwrap(), sample());
            completion = Some(done);
        });
        // The UI continues updating without waiting for dialog completion, and
        // repeat requests cannot overwrite the image or open a second dialog.
        request(world, Preset::Double);
        assert!(!world.has_resource::<rndr_render::NextPaint>());
        update_with(world, |_, _, _| panic!("duplicate export"));
        assert!(matches!(
            world.resource::<ExportState>(),
            Some(ExportState::Exporting(_))
        ));
        completion.take().unwrap().send(()).unwrap();
        update_with(world, |_, _, _| panic!("duplicate export"));
        assert!(matches!(
            world.resource::<ExportState>(),
            Some(ExportState::Idle)
        ));
        request(world, Preset::Native);
        assert!(world.has_resource::<rndr_render::NextPaint>());
    }

    #[test]
    fn screenshot_save_preserves_png_pixels_and_handles_cancel_and_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("explicit.extension");
        assert_eq!(save(sample(), None).unwrap(), None);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let message = save(sample(), Some(path.clone())).unwrap().unwrap();
        assert!(message.contains("2 × 1 px"));
        let bytes = std::fs::read(&path).unwrap();
        let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8();
        assert_eq!(decoded.dimensions(), (2, 1));
        assert_eq!(decoded.as_raw(), &sample().rgba);
        assert!(save(sample(), Some(dir.path().join("missing/fail.png"))).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn screenshot_panel_rejects_off_main_thread_without_modal_fallback() {
        let result = std::thread::spawn(|| mac_save_panel("test.png").blocking_recv().unwrap())
            .join()
            .unwrap();
        assert!(result.unwrap_err().contains("main thread"));
    }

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
