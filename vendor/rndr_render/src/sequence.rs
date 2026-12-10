//! Deterministic frame sequences from a [`rndr_core::ManualClock`].
//!
//! Feature `capture` gates this module. It does not enable `observe`, start a
//! window, or link ffmpeg. Each presented frame advances the installed clock
//! so its [`rndr_core::Time::now`] is the nearest nanosecond to `index / fps`,
//! runs one update/layout/paint (or several shorter updates, then one paint),
//! and hands the image to a [`crate::sequence::FrameSink`].
//!
//! Browser, media, and terminal views read wall time and operating-system
//! resources. They are not deterministic under this clock.
//!
//! [`crate::sequence::FrameSequence::render`] writes the headless export.
//! [`crate::sequence::FrameSequence::render_textures`] hands over the sampleable texture.
//! [`crate::sequence::FrameSequence::render_projected`] draws that texture with
//! [`crate::stage::Stage`] and then runs [`crate::post::PostChain`].
//! [`crate::sequence::FrameSequence::render_surface`] does the same draw from a
//! [`crate::projected::ProjectedSurface`] on an entity. The UI target has no
//! depth buffer. The stage pass does, and the post chain samples the resolved
//! linear depth, not the multisampled hardware depth.
//!
//! Substeps exist so scroll flings and stepped physics see a bounded delta
//! when `1/fps` is long. Springs are closed form, so the value at the
//! presented time does not depend on the split. Timers fire on the substep
//! that crosses their deadline, and the image is the state after the last
//! substep. [`std::time::Duration::ZERO`] passed to
//! [`crate::sequence::FrameSequence::with_max_substep`] is one update per frame.
//!
//! Reduced motion is the application's. [`crate::sequence::CaptureApp`] publishes
//! [`rndr_core::SystemAppearance::default`], which does not reduce motion and does not
//! follow the desktop portal. The caret stays visible when
//! [`rndr_core::SystemAppearance::reduced_motion`] is set. That flag, or
//! [`rndr_core::motion::MotionSettings::reduced_motion`], makes position,
//! scale, and rotation jump, gives opacity a short fade, jumps a scroll
//! glide, and does not start physics coasts.
//!
//! [`crate::Exporter::render_frame_texture`] draws the same frame into a
//! sampleable texture. [`crate::sequence::FrameSequence::render_textures`]
//! hands that texture to a [`crate::sequence::GpuFrameSink`].
//! [`crate::FrameFormat::Linear16`] stores linear light; byte sinks encode it
//! back to sRGB. The UI target has no depth buffer. [`crate::sequence::FrameSequence::render_projected`]
//! is the path that projects it and runs the post chain. Grain in that chain
//! is seeded from the frame index and the tonemap seed, not from the wall clock.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use rndr_core::clock::Clock;
use rndr_core::{
    publish_system_appearance, App, InlineExecutor, Input, ManualClock, NopWake, SystemAppearance,
    Viewport,
};

use crate::export::{self, ExportError, FrameFormat, FrameTexture, RgbaImage};
use crate::Exporter;

/// Longest default integration step: 1/120 second.
pub const DEFAULT_SUBSTEP: Duration = Duration::from_nanos(1_000_000_000 / 120);

/// Upper bound on updates inside one presented frame.
const MAX_SUBSTEPS: u64 = 240;

/// Why a sequence did not finish.
#[derive(Debug)]
pub enum SequenceError {
    /// `fps` is not finite and positive, or `1/fps` rounds to zero nanoseconds.
    InvalidFps,
    /// `scale` is not finite and positive, or the logical size is not.
    InvalidScale,
    /// The output size is empty or above the export cap.
    Size(ExportError),
    /// Headless draw or PNG encode failed.
    Export(ExportError),
    /// The frame index cannot be stored as a [`Duration`].
    Duration,
    /// A sink path or file name is not usable.
    OutputPath,
    /// The PNG pattern needs exactly one `{index}` or `{index:0N}` placeholder.
    Pattern,
    /// ffmpeg was not on `PATH`.
    FfmpegMissing,
    /// libx264's yuv420p output needs even width and height.
    OddVideoSize {
        /// Requested width in pixels.
        width: u32,
        /// Requested height in pixels.
        height: u32,
    },
    /// ffmpeg exited without a movie. `message` is the tail of its stderr.
    FfmpegExit {
        /// Process status code, or `-1` when the process had none.
        status: i32,
        /// Truncated stderr. Encoder text, not application content.
        message: String,
    },
    /// The sink was already finished.
    Closed,
    /// Filesystem or pipe failure.
    Io(std::io::Error),
    /// [`crate::sequence::FrameSequence::render_surface`] found no live
    /// [`crate::projected::ProjectedSurface`].
    NoSurface,
}

impl std::fmt::Display for SequenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidFps => write!(f, "frame rate must be a positive finite number"),
            Self::InvalidScale => write!(f, "scale must be a positive finite number"),
            Self::Size(err) | Self::Export(err) => write!(f, "{err}"),
            Self::Duration => write!(f, "frame time does not fit in a duration"),
            Self::OutputPath => write!(f, "output path is empty or starts with '-'"),
            Self::Pattern => write!(
                f,
                "png pattern needs one {{index}} or {{index:0N}} placeholder"
            ),
            Self::FfmpegMissing => write!(f, "ffmpeg was not found on PATH"),
            Self::OddVideoSize { width, height } => {
                write!(f, "ffmpeg output {width}x{height} must be even")
            }
            Self::FfmpegExit { status, message } => {
                if message.is_empty() {
                    write!(f, "ffmpeg exited with status {status}")
                } else {
                    write!(f, "ffmpeg exited with status {status}: {message}")
                }
            }
            Self::Closed => write!(f, "frame sink is already finished"),
            Self::Io(err) => write!(f, "{err}"),
            Self::NoSurface => write!(f, "no projected surface"),
        }
    }
}

impl std::error::Error for SequenceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Size(err) | Self::Export(err) => Some(err),
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

/// Receives one presented image per frame, in order.
pub trait FrameSink {
    /// Store frame `index`, presented at `time`.
    fn write_frame(
        &mut self,
        index: u64,
        time: Duration,
        image: &RgbaImage,
    ) -> Result<(), SequenceError>;

    /// Flush after the last frame. The default does nothing.
    fn finish(&mut self) -> Result<(), SequenceError> {
        Ok(())
    }
}

/// PNG files in one directory.
///
/// `pattern` contains `{index}` or `{index:0N}` (N from 1 to 16), for example
/// `frame_{index:06}.png`. Existing files of those names are replaced. The
/// directory is created if it is missing.
pub struct PngSequence {
    dir: PathBuf,
    pattern: String,
    written: u64,
}

impl PngSequence {
    /// Create `dir` and check `pattern`.
    pub fn new(dir: impl Into<PathBuf>, pattern: impl Into<String>) -> Result<Self, SequenceError> {
        let dir = dir.into();
        let pattern = pattern.into();
        format_frame_name(&pattern, 0)?;
        format_frame_name(&pattern, 1)?;
        std::fs::create_dir_all(&dir).map_err(SequenceError::Io)?;
        Ok(Self {
            dir,
            pattern,
            written: 0,
        })
    }

    /// How many frames have been written.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// Destination for `index`, without writing it.
    pub fn path(&self, index: u64) -> Result<PathBuf, SequenceError> {
        Ok(self.dir.join(format_frame_name(&self.pattern, index)?))
    }
}

impl FrameSink for PngSequence {
    fn write_frame(
        &mut self,
        index: u64,
        _time: Duration,
        image: &RgbaImage,
    ) -> Result<(), SequenceError> {
        let path = self.path(index)?;
        let bytes = crate::encode_png(image).map_err(SequenceError::Export)?;
        std::fs::write(path, bytes).map_err(SequenceError::Io)?;
        self.written = self.written.saturating_add(1);
        Ok(())
    }
}

/// Raw RGBA frames streamed to an ffmpeg process.
///
/// The encoder is invoked as `ffmpeg` on `PATH`. Nothing is linked at build
/// time. Missing ffmpeg is [`SequenceError::FfmpegMissing`]. Width and height
/// must be even because the output pixel format is yuv420p. Dropping the pipe
/// closes stdin and waits for the process.
pub struct FfmpegPipe {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    stderr: Option<JoinHandle<()>>,
    log: Arc<Mutex<Vec<u8>>>,
    width: u32,
    height: u32,
    finished: bool,
}

impl FfmpegPipe {
    /// Spawn `ffmpeg` writing `path`. `fps` is the input frame rate.
    pub fn new(
        path: impl AsRef<Path>,
        width: u32,
        height: u32,
        fps: f64,
    ) -> Result<Self, SequenceError> {
        Self::open("ffmpeg", path.as_ref(), width, height, fps)
    }

    fn open(
        program: &str,
        path: &Path,
        width: u32,
        height: u32,
        fps: f64,
    ) -> Result<Self, SequenceError> {
        if !fps.is_finite() || fps <= 0.0 {
            return Err(SequenceError::InvalidFps);
        }
        export::check_size(width, height).map_err(SequenceError::Size)?;
        if !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(SequenceError::OddVideoSize { width, height });
        }
        let text = path.as_os_str().to_string_lossy();
        if text.is_empty() || text.starts_with('-') {
            return Err(SequenceError::OutputPath);
        }
        let mut child = Command::new(program)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-s",
                &format!("{width}x{height}"),
                "-framerate",
                &format!("{fps}"),
                "-i",
                "pipe:0",
                "-an",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+faststart",
            ])
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    SequenceError::FfmpegMissing
                } else {
                    SequenceError::Io(err)
                }
            })?;
        let stdin = child.stdin.take().ok_or_else(|| {
            SequenceError::Io(std::io::Error::other("ffmpeg did not provide stdin"))
        })?;
        let log = Arc::new(Mutex::new(Vec::new()));
        let stderr = child.stderr.take().map(|mut pipe| {
            let log = Arc::clone(&log);
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                *log.lock().unwrap_or_else(|err| err.into_inner()) = buf;
            })
        });
        Ok(Self {
            child: Some(child),
            stdin: Some(stdin),
            stderr,
            log,
            width,
            height,
            finished: false,
        })
    }

    fn shutdown(&mut self) -> Result<(), SequenceError> {
        if self.finished {
            return Ok(());
        }
        self.finished = true;
        drop(self.stdin.take());
        let status = match self.child.take() {
            Some(mut child) => child.wait().map_err(SequenceError::Io)?,
            None => return Ok(()),
        };
        if let Some(handle) = self.stderr.take() {
            let _ = handle.join();
        }
        if status.success() {
            return Ok(());
        }
        let bytes = self
            .log
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone();
        Err(SequenceError::FfmpegExit {
            status: status.code().unwrap_or(-1),
            message: stderr_tail(&bytes),
        })
    }
}

impl FrameSink for FfmpegPipe {
    fn write_frame(
        &mut self,
        _index: u64,
        _time: Duration,
        image: &RgbaImage,
    ) -> Result<(), SequenceError> {
        if self.finished {
            return Err(SequenceError::Closed);
        }
        let expect = (self.width as usize)
            .saturating_mul(self.height as usize)
            .saturating_mul(4);
        if image.width != self.width || image.height != self.height || image.rgba.len() != expect {
            return Err(SequenceError::Export(ExportError::Empty));
        }
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| SequenceError::Io(std::io::Error::other("ffmpeg stdin is closed")))?;
        stdin.write_all(&image.rgba).map_err(SequenceError::Io)?;
        Ok(())
    }

    fn finish(&mut self) -> Result<(), SequenceError> {
        self.shutdown()
    }
}

impl Drop for FfmpegPipe {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

/// Headless app whose clock, wake, viewport, and appearance are set for capture.
///
/// Call this before the first [`App::update`]. It replaces the clock, wake,
/// and executor. The logical viewport is `width / scale` by `height / scale`
/// points, and [`Viewport::scale`] is `scale`. Pass those same pixel dimensions
/// and scale to [`FrameSequence`].
///
/// With the `parley` feature, the text engine is [`crate::ParleyText::bundled`]
/// (Inter, and the bundled fallback faces). Without it, the first frame keeps
/// the builtin bitmap engine.
///
/// [`SystemAppearance`] is the default: no dark preference, no accent, motion
/// not reduced. Capture does not subscribe to the desktop appearance portal.
/// Set [`SystemAppearance::reduced_motion`] for a solid caret. That flag, or
/// [`rndr_core::motion::MotionSettings::reduced_motion`], is what makes
/// offsets jump. See the module docs.
pub struct CaptureApp {
    /// Application driven by [`FrameSequence::render`].
    pub app: App,
    clock: Arc<ManualClock>,
}

impl CaptureApp {
    /// Manual clock at zero, headless wake and executor, viewport, appearance.
    pub fn new(width: u32, height: u32, scale: f32) -> Result<Self, SequenceError> {
        check_capture_size(width, height, scale)?;
        let mut app = App::new();
        let clock = ManualClock::handle();
        app.set_clock(Arc::clone(&clock) as Arc<dyn Clock>);
        app.set_wake(Arc::new(NopWake));
        app.set_executor(Arc::new(InlineExecutor::new(None)));
        let points_w = width as f32 / scale;
        let points_h = height as f32 / scale;
        app.world_mut().insert_resource(Viewport {
            width: points_w,
            height: points_h,
            scale,
            ..Viewport::default()
        });
        publish_system_appearance(app.world_mut(), SystemAppearance::default());
        #[cfg(feature = "parley")]
        {
            let engine: Arc<dyn rndr_core::TextEngine> = Arc::new(crate::ParleyText::bundled());
            app.world_mut().insert_resource(engine);
        }
        Ok(Self { app, clock })
    }

    /// Clock [`FrameSequence`] advances. Do not advance it from a script.
    pub fn clock(&self) -> &ManualClock {
        &self.clock
    }
}

/// fps, pixel size, and scale for one recording.
///
/// `scale` is physical pixels per logical point and must stay equal to
/// [`Viewport::scale`]. The image is exactly `width` by `height` pixels.
pub struct FrameSequence {
    fps: f64,
    width: u32,
    height: u32,
    scale: f32,
    max_substep: Duration,
    format: FrameFormat,
}

impl FrameSequence {
    /// `fps` frames per second at `width` by `height` physical pixels.
    ///
    /// The default substep is [`DEFAULT_SUBSTEP`].
    pub fn new(fps: f64, width: u32, height: u32, scale: f32) -> Result<Self, SequenceError> {
        if !fps.is_finite() || fps <= 0.0 || instant_ns(fps, 1)? == 0 {
            return Err(SequenceError::InvalidFps);
        }
        check_capture_size(width, height, scale)?;
        Ok(Self {
            fps,
            width,
            height,
            scale,
            max_substep: DEFAULT_SUBSTEP,
            format: FrameFormat::Srgb8,
        })
    }

    /// Color target for [`Self::render`] and [`Self::render_textures`].
    ///
    /// [`FrameFormat::Srgb8`] is the default and matches [`Exporter::render_frame`].
    /// [`FrameFormat::Linear16`] draws in linear light and [`Self::render`]
    /// encodes that back to 8-bit sRGB for the sink.
    pub fn with_format(mut self, format: FrameFormat) -> Self {
        self.format = format;
        self
    }

    /// Target selected by [`Self::with_format`].
    pub fn format(&self) -> FrameFormat {
        self.format
    }

    /// Largest clock step passed to one update.
    ///
    /// [`Duration::ZERO`] presents every frame with a single update. A step
    /// longer than `1/fps` also does. Shorter steps are split so they sum to
    /// exactly the frame's nanoseconds, at most 240 updates per frame.
    pub fn with_max_substep(mut self, step: Duration) -> Self {
        self.max_substep = step;
        self
    }

    /// Frames per second.
    pub fn fps(&self) -> f64 {
        self.fps
    }

    /// Physical width and height.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Physical pixels per logical point.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Presentation time of `index`: the nearest nanosecond to `index / fps`.
    pub fn time_at(&self, index: u64) -> Result<Duration, SequenceError> {
        Ok(Duration::from_nanos(instant_ns(self.fps, index)?))
    }

    /// Present `frames` images.
    ///
    /// `on_frame` runs at the start of frame `index`, before that frame's
    /// clock advance and update. `time` is the time the presented image will
    /// sample ([`Self::time_at`]). [`rndr_core::Time`] still shows the previous frame
    /// until the update. The callback scripts input and application state.
    /// One-frame edges (press, release, scroll, keys, and text) are cleared
    /// after each update, including between substeps. Held `down`, pointer
    /// position, and modifiers stay until the script replaces them.
    ///
    /// The first frame does not advance the clock, so index 0 is time zero
    /// when the clock was still zero. Later frames advance by exactly the
    /// difference of [`Self::time_at`].
    ///
    /// ```no_run
    /// use rndr_render::sequence::{CaptureApp, FrameSequence, PngSequence};
    /// use rndr_render::Exporter;
    ///
    /// let sequence = FrameSequence::new(24.0, 320, 180, 1.0).expect("fps");
    /// let mut capture = CaptureApp::new(320, 180, 1.0).expect("viewport");
    /// let mut exporter = Exporter::new().expect("adapter");
    /// let mut sink = PngSequence::new("frames", "frame_{index:06}.png").expect("pattern");
    /// sequence
    ///     .render(&mut capture, &mut exporter, 2, &mut sink, |_index, _time, _app| {})
    ///     .expect("record");
    /// ```
    pub fn render<S: FrameSink>(
        &self,
        capture: &mut CaptureApp,
        exporter: &mut Exporter,
        frames: u64,
        sink: &mut S,
        mut on_frame: impl FnMut(u64, Duration, &mut App),
    ) -> Result<(), SequenceError> {
        if frames > 0 {
            let _ = self.time_at(frames - 1)?;
        }
        for index in 0..frames {
            let time = self.time_at(index)?;
            on_frame(index, time, &mut capture.app);
            let parts = if index == 0 {
                vec![0]
            } else {
                let previous = instant_ns(self.fps, index - 1)?;
                let now = instant_ns(self.fps, index)?;
                split_nanos(now.saturating_sub(previous), self.max_substep)
            };
            let last = parts.len() - 1;
            for (step, part) in parts.into_iter().enumerate() {
                if part > 0 {
                    capture.clock.advance(Duration::from_nanos(part));
                }
                if step == last {
                    let image = self.present(&mut capture.app, exporter)?;
                    sink.write_frame(index, time, &image)?;
                } else {
                    capture.app.update();
                }
                consume_edges(&mut capture.app);
            }
        }
        sink.finish()?;
        Ok(())
    }

    /// Present `frames` as GPU textures instead of encoded images.
    ///
    /// The sink can sample [`FrameTexture`] or call [`Exporter::read_frame_texture`]
    /// when it also wants bytes. [`Self::with_format`] chooses 8-bit sRGB or
    /// linear half-float. There is no depth attachment.
    pub fn render_textures<G: GpuFrameSink>(
        &self,
        capture: &mut CaptureApp,
        exporter: &mut Exporter,
        frames: u64,
        sink: &mut G,
        mut on_frame: impl FnMut(u64, Duration, &mut App),
    ) -> Result<(), SequenceError> {
        if frames > 0 {
            let _ = self.time_at(frames - 1)?;
        }
        for index in 0..frames {
            let time = self.time_at(index)?;
            on_frame(index, time, &mut capture.app);
            let parts = self.parts(index)?;
            let last = parts.len() - 1;
            for (step, part) in parts.into_iter().enumerate() {
                if part > 0 {
                    capture.clock.advance(Duration::from_nanos(part));
                }
                if step == last {
                    let texture = self.present_texture(&mut capture.app, exporter)?;
                    sink.write_gpu_frame(index, time, &texture, exporter)?;
                } else {
                    capture.app.update();
                }
                consume_edges(&mut capture.app);
            }
        }
        sink.finish()?;
        Ok(())
    }

    /// Present `frames` as UI, then a projective stage, then the post chain.
    ///
    /// [`Self::format`] must be [`FrameFormat::Linear16`]. `stage` and `post`
    /// share a pixel size, which is the output. The sequence size is the UI
    /// capture and may be larger ([`crate::stage::Stage::SUPERSAMPLE`]).
    ///
    /// `on_frame` runs before the clock advance, as in [`Self::render`].
    /// `scene` runs after the UI texture exists and returns the camera and
    /// the quads for that frame. The chain order is depth of field, bloom,
    /// subpixel mask, then tonemap. The sink receives the sRGB readback.
    /// `scene`'s frame index is the grain seed.
    #[allow(clippy::too_many_arguments)]
    pub fn render_projected<S: FrameSink>(
        &self,
        capture: &mut CaptureApp,
        exporter: &mut Exporter,
        frames: u64,
        stage: &mut crate::stage::Stage,
        post: &mut crate::post::PostChain,
        mut scene: impl FnMut(
            u64,
            Duration,
            &FrameTexture,
            &mut App,
        ) -> (crate::stage::Camera, Vec<crate::stage::ProjectedQuad>),
        sink: &mut S,
        mut on_frame: impl FnMut(u64, Duration, &mut App),
    ) -> Result<(), SequenceError> {
        if self.format != FrameFormat::Linear16 {
            return Err(SequenceError::Export(ExportError::Format));
        }
        let (stage_w, stage_h) = stage.size();
        let (post_w, post_h) = post.size();
        if stage_w != post_w || stage_h != post_h {
            return Err(SequenceError::Export(ExportError::Mismatch {
                expected_width: stage_w,
                expected_height: stage_h,
                width: post_w,
                height: post_h,
            }));
        }
        if frames > 0 {
            let _ = self.time_at(frames - 1)?;
        }
        for index in 0..frames {
            let time = self.time_at(index)?;
            on_frame(index, time, &mut capture.app);
            let parts = self.parts(index)?;
            let last = parts.len() - 1;
            for (step, part) in parts.into_iter().enumerate() {
                if part > 0 {
                    capture.clock.advance(Duration::from_nanos(part));
                }
                if step == last {
                    let texture = self.present_texture(&mut capture.app, exporter)?;
                    let (camera, quads) = scene(index, time, &texture, &mut capture.app);
                    let frame = stage
                        .project(exporter, &camera, &quads)
                        .map_err(SequenceError::Export)?;
                    let depth = stage
                        .linear_depth()
                        .ok_or(SequenceError::Export(ExportError::Device))?;
                    let output = post
                        .apply(exporter, &frame, &depth, &camera, index)
                        .map_err(SequenceError::Export)?;
                    let image = post
                        .read(exporter, &output)
                        .map_err(SequenceError::Export)?;
                    sink.write_frame(index, time, &image)?;
                } else {
                    capture.app.update();
                }
                consume_edges(&mut capture.app);
            }
        }
        sink.finish()?;
        Ok(())
    }

    /// Present `frames` from the [`crate::projected::ProjectedSurface`] in the world.
    ///
    /// [`Self::format`] is not consulted. The subtree is captured in
    /// [`FrameFormat::Linear16`], projected, and passed through that entity's
    /// post chain. The sequence size must equal the surface's capture size
    /// (`width * scale` by `height * scale`) and [`Self::scale`] must equal
    /// the surface scale, because that is the viewport the subtree was laid
    /// out in.
    ///
    /// `on_frame` runs before the clock advance, as in [`Self::render`].
    /// Component edits there, including the model, the lens, and the post
    /// config, apply to the image presented for that index. When several
    /// surfaces are alive, the one with the lowest entity index is presented
    /// and the others are left idle. When none is alive, the call returns
    /// [`SequenceError::NoSurface`] after dropping any stage the removed
    /// node was holding.
    ///
    /// [`Self::render_projected`] is unchanged. It does not read this component.
    pub fn render_surface<S: FrameSink>(
        &self,
        capture: &mut CaptureApp,
        exporter: &mut Exporter,
        frames: u64,
        sink: &mut S,
        mut on_frame: impl FnMut(u64, Duration, &mut App),
    ) -> Result<(), SequenceError> {
        if frames > 0 {
            let _ = self.time_at(frames - 1)?;
        }
        for index in 0..frames {
            let time = self.time_at(index)?;
            on_frame(index, time, &mut capture.app);
            let parts = self.parts(index)?;
            let last = parts.len() - 1;
            for (step, part) in parts.into_iter().enumerate() {
                if part > 0 {
                    capture.clock.advance(Duration::from_nanos(part));
                }
                if step == last {
                    capture.app.update();
                    let image = crate::projected::draw_surface(
                        &mut capture.app,
                        exporter,
                        index,
                        Some((self.width, self.height, self.scale)),
                    )?;
                    sink.write_frame(index, time, &image)?;
                } else {
                    capture.app.update();
                }
                consume_edges(&mut capture.app);
            }
        }
        sink.finish()?;
        Ok(())
    }

    fn parts(&self, index: u64) -> Result<Vec<u64>, SequenceError> {
        if index == 0 {
            return Ok(vec![0]);
        }
        let previous = instant_ns(self.fps, index - 1)?;
        let now = instant_ns(self.fps, index)?;
        Ok(split_nanos(now.saturating_sub(previous), self.max_substep))
    }

    fn present(&self, app: &mut App, exporter: &mut Exporter) -> Result<RgbaImage, SequenceError> {
        let width = self.width;
        let height = self.height;
        let scale = self.scale;
        let format = self.format;
        let (_, image) = rndr_paint::frame_with_snapshot_frame(app, |world, frame| match format {
            FrameFormat::Srgb8 => exporter.render_frame(Some(world), frame, width, height, scale),
            FrameFormat::Linear16 => {
                let texture = exporter.render_frame_texture(
                    Some(world),
                    frame,
                    width,
                    height,
                    scale,
                    FrameFormat::Linear16,
                )?;
                exporter.read_frame_texture(&texture)
            }
        });
        image.map_err(SequenceError::Export)
    }

    fn present_texture(
        &self,
        app: &mut App,
        exporter: &mut Exporter,
    ) -> Result<FrameTexture, SequenceError> {
        let width = self.width;
        let height = self.height;
        let scale = self.scale;
        let format = self.format;
        let (_, texture) = rndr_paint::frame_with_snapshot_frame(app, |world, frame| {
            exporter.render_frame_texture(Some(world), frame, width, height, scale, format)
        });
        texture.map_err(SequenceError::Export)
    }
}

/// Receives one sampleable texture per presented frame.
pub trait GpuFrameSink {
    /// `texture` is the frame. `exporter` can read it back without another draw.
    fn write_gpu_frame(
        &mut self,
        index: u64,
        time: Duration,
        texture: &FrameTexture,
        exporter: &mut Exporter,
    ) -> Result<(), SequenceError>;

    /// Flush after the last frame. The default does nothing.
    fn finish(&mut self) -> Result<(), SequenceError> {
        Ok(())
    }
}

fn check_capture_size(width: u32, height: u32, scale: f32) -> Result<(), SequenceError> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err(SequenceError::InvalidScale);
    }
    export::check_size(width, height).map_err(SequenceError::Size)?;
    let points_w = width as f32 / scale;
    let points_h = height as f32 / scale;
    if !points_w.is_finite() || !points_h.is_finite() || points_w <= 0.0 || points_h <= 0.0 {
        return Err(SequenceError::InvalidScale);
    }
    Ok(())
}

fn instant_ns(fps: f64, index: u64) -> Result<u64, SequenceError> {
    if !fps.is_finite() || fps <= 0.0 {
        return Err(SequenceError::InvalidFps);
    }
    let ns = (index as f64) * 1_000_000_000.0 / fps;
    if !ns.is_finite() || !(0.0..u64::MAX as f64).contains(&ns) {
        return Err(SequenceError::Duration);
    }
    Ok(ns.round() as u64)
}

fn split_nanos(total: u64, max_substep: Duration) -> Vec<u64> {
    if total == 0 {
        return vec![0];
    }
    let max_ns = if max_substep.is_zero() {
        total
    } else {
        u64::try_from(max_substep.as_nanos())
            .unwrap_or(u64::MAX)
            .max(1)
    };
    let cap = MAX_SUBSTEPS.min(total);
    let count = total.div_ceil(max_ns).clamp(1, cap);
    let base = total / count;
    let extra = total % count;
    (0..count).map(|i| base + u64::from(i < extra)).collect()
}

fn consume_edges(app: &mut App) {
    let Some(input) = app.world_mut().resource_mut::<Input>() else {
        return;
    };
    input.pointer.pressed = false;
    input.pointer.released = false;
    input.pointer.press_at = None;
    input.scroll = [0.0, 0.0];
    input.keys.clear();
    input.key = None;
    input.chars.clear();
    input.ime_preedit.clear();
    input.ime_cursor = None;
    input.ime_commit.clear();
}

fn format_frame_name(pattern: &str, index: u64) -> Result<String, SequenceError> {
    let Some(start) = pattern.find("{index") else {
        return Err(SequenceError::Pattern);
    };
    let rest = &pattern[start..];
    let Some(end) = rest.find('}') else {
        return Err(SequenceError::Pattern);
    };
    let token = &rest[..=end];
    if pattern[start + token.len()..].contains("{index") {
        return Err(SequenceError::Pattern);
    }
    let body = &token[1..token.len() - 1];
    let width = if body == "index" {
        None
    } else if let Some(spec) = body.strip_prefix("index:0") {
        if spec.is_empty() || spec.len() > 2 || !spec.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(SequenceError::Pattern);
        }
        let places: usize = spec.parse().map_err(|_| SequenceError::Pattern)?;
        if !(1..=16).contains(&places) {
            return Err(SequenceError::Pattern);
        }
        Some(places)
    } else {
        return Err(SequenceError::Pattern);
    };
    let number = match width {
        Some(places) => format!("{index:0places$}"),
        None => index.to_string(),
    };
    let name = format!(
        "{}{number}{}",
        &pattern[..start],
        &pattern[start + token.len()..]
    );
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        return Err(SequenceError::Pattern);
    }
    Ok(name)
}

fn stderr_tail(bytes: &[u8]) -> String {
    let start = bytes.len().saturating_sub(1024);
    String::from_utf8_lossy(&bytes[start..]).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rndr_core::clock::Clock;
    use rndr_core::{
        caret_visible, publish_system_appearance, set_parent, Caret, Chrome, Color, Focus, Label,
        Layout, Pointer, Schedule, Scroll, Shell, Size, SystemAppearance, TextField, Time,
    };

    fn must_err<T>(result: Result<T, SequenceError>) -> SequenceError {
        match result {
            Ok(_) => panic!("expected an error"),
            Err(err) => err,
        }
    }

    #[derive(Default)]
    struct MemSink(Vec<RgbaImage>);

    impl FrameSink for MemSink {
        fn write_frame(
            &mut self,
            _index: u64,
            _time: Duration,
            image: &RgbaImage,
        ) -> Result<(), SequenceError> {
            self.0.push(image.clone());
            Ok(())
        }
    }

    #[derive(Default)]
    struct Samples(Vec<Duration>);

    fn record_time(world: &mut rndr_core::World) {
        let now = world.resource::<Time>().unwrap().now;
        world.resource_mut::<Samples>().unwrap().0.push(now);
    }

    struct Swatch(rndr_core::Entity);

    fn paint_clock(world: &mut rndr_core::World) {
        let entity = world.resource::<Swatch>().unwrap().0;
        let frame = world.resource::<Time>().unwrap().frame;
        let c = (frame as f32 * 0.2).min(1.0);
        if let Some(color) = world.get_mut::<Color>(entity) {
            *color = Color::rgb(c, 0.2, 0.6);
        }
    }

    fn solid(capture: &mut CaptureApp) -> rndr_core::Entity {
        capture.app.world_mut().spawn((
            Layout {
                width: Size::Px(32.0),
                height: Size::Px(24.0),
                ..Layout::row()
            },
            Color::rgb(0.1, 0.2, 0.3),
        ))
    }

    #[test]
    fn time_at_is_index_over_fps_to_the_nanosecond() {
        let sequence = FrameSequence::new(24.0, 16, 16, 1.0).unwrap();
        for index in 0..48 {
            let got = sequence.time_at(index).unwrap();
            let nanos = (index as f64) * 1_000_000_000.0 / 24.0;
            assert_eq!(got, Duration::from_nanos(nanos.round() as u64));
            let seconds = index as f64 / 24.0;
            assert!((got.as_secs_f64() - seconds).abs() < 1e-9);
        }
        assert!(matches!(
            FrameSequence::new(0.0, 8, 8, 1.0),
            Err(SequenceError::InvalidFps)
        ));
        assert!(matches!(
            FrameSequence::new(f64::NAN, 8, 8, 1.0),
            Err(SequenceError::InvalidFps)
        ));
        assert!(matches!(
            FrameSequence::new(24.0, 0, 8, 1.0),
            Err(SequenceError::Size(_))
        ));
        assert!(matches!(
            FrameSequence::new(24.0, 8, 8, 0.0),
            Err(SequenceError::InvalidScale)
        ));
        assert!(matches!(
            FrameSequence::new(24.0, 9000, 16, 1.0),
            Err(SequenceError::Size(_))
        ));
    }

    #[test]
    fn png_sequence_names_and_count() {
        let dir = std::env::temp_dir().join(format!("rndr-seq-png-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut sink = PngSequence::new(&dir, "frame_{index:04}.png").unwrap();
        assert_eq!(sink.path(0).unwrap(), dir.join("frame_0000.png"));
        assert_eq!(sink.path(12).unwrap(), dir.join("frame_0012.png"));
        let image = RgbaImage {
            width: 1,
            height: 1,
            rgba: vec![9, 8, 7, 255],
        };
        sink.write_frame(0, Duration::ZERO, &image).unwrap();
        sink.write_frame(12, Duration::from_millis(500), &image)
            .unwrap();
        sink.finish().unwrap();
        assert_eq!(sink.written(), 2);
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["frame_0000.png", "frame_0012.png"]);
        let bytes = std::fs::read(dir.join("frame_0000.png")).unwrap();
        assert!(bytes.starts_with(b"\x89PNG"));
        assert!(PngSequence::new(&dir, "plain.png").is_err());
        assert!(PngSequence::new(&dir, "a/{index}.png").is_err());
        assert!(PngSequence::new(&dir, "{index:0}.png").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_ffmpeg_is_a_clear_error() {
        let err = must_err(FfmpegPipe::open(
            "rndr-there-is-no-ffmpeg-binary",
            Path::new("out.mp4"),
            16,
            16,
            24.0,
        ));
        assert!(matches!(err, SequenceError::FfmpegMissing));
        assert!(err.to_string().contains("ffmpeg"));
        let err = must_err(FfmpegPipe::new("clip.mp4", 15, 16, 24.0));
        assert!(matches!(
            err,
            SequenceError::OddVideoSize {
                width: 15,
                height: 16
            }
        ));
        let err = must_err(FfmpegPipe::new("-clip.mp4", 16, 16, 24.0));
        assert!(matches!(err, SequenceError::OutputPath));
    }

    #[test]
    fn clock_steps_are_index_over_fps() {
        let sequence = FrameSequence::new(24.0, 32, 24, 1.0)
            .unwrap()
            .with_max_substep(Duration::ZERO);
        let mut capture = CaptureApp::new(32, 24, 1.0).unwrap();
        solid(&mut capture);
        capture.app.world_mut().insert_resource(Samples::default());
        capture.app.add_system(Schedule::Update, record_time);
        let mut exporter = Exporter::new().expect("graphics adapter");
        let mut sink = MemSink::default();
        sequence
            .render(
                &mut capture,
                &mut exporter,
                4,
                &mut sink,
                |index, time, app| {
                    assert_eq!(time, sequence.time_at(index).unwrap());
                    if index == 0 {
                        assert_eq!(app.world().resource::<Time>().unwrap().now, Duration::ZERO);
                    }
                },
            )
            .unwrap();
        let samples = &capture.app.world().resource::<Samples>().unwrap().0;
        assert_eq!(samples.len(), 4);
        assert_eq!(sink.0.len(), 4);
        for (index, sample) in samples.iter().enumerate() {
            assert_eq!(
                *sample,
                sequence.time_at(index as u64).unwrap(),
                "frame {index}"
            );
        }
        assert_eq!(capture.clock().elapsed(), sequence.time_at(3).unwrap());
    }

    #[test]
    fn substeps_sum_to_the_frame_and_land_on_its_time() {
        let sequence = FrameSequence::new(1.0, 32, 24, 1.0)
            .unwrap()
            .with_max_substep(Duration::from_millis(250));
        let mut capture = CaptureApp::new(32, 24, 1.0).unwrap();
        solid(&mut capture);
        capture.app.world_mut().insert_resource(Samples::default());
        capture.app.add_system(Schedule::Update, record_time);
        let mut exporter = Exporter::new().expect("graphics adapter");
        let mut sink = MemSink::default();
        sequence
            .render(&mut capture, &mut exporter, 2, &mut sink, |_, _, _| {})
            .unwrap();
        assert_eq!(sink.0.len(), 2);
        let samples = &capture.app.world().resource::<Samples>().unwrap().0;
        let expect = [0, 250, 500, 750, 1000].map(Duration::from_millis);
        assert_eq!(samples.as_slice(), &expect);
        assert_eq!(capture.clock().elapsed(), Duration::from_secs(1));
    }

    #[test]
    fn the_same_script_is_byte_identical() {
        let sequence = FrameSequence::new(24.0, 32, 24, 1.0).unwrap();
        let mut exporter = Exporter::new().expect("graphics adapter");
        let run = |exporter: &mut Exporter| {
            let mut capture = CaptureApp::new(32, 24, 1.0).unwrap();
            let entity = solid(&mut capture);
            capture.app.world_mut().insert_resource(Swatch(entity));
            capture.app.add_system(Schedule::Update, paint_clock);
            let mut sink = MemSink::default();
            sequence
                .render(&mut capture, exporter, 3, &mut sink, |_, _, _| {})
                .unwrap();
            sink.0
        };
        let first = run(&mut exporter);
        let second = run(&mut exporter);
        assert_eq!(first.len(), 3);
        assert_ne!(first[0].rgba, first[1].rgba);
        assert_eq!(first, second);
        let mut fresh = Exporter::new().expect("graphics adapter");
        assert_eq!(first, run(&mut fresh));
    }

    #[test]
    fn caret_blink_phase_follows_the_clock() {
        let sequence = FrameSequence::new(24.0, 32, 24, 1.0)
            .unwrap()
            .with_max_substep(Duration::ZERO);
        let mut capture = CaptureApp::new(32, 24, 1.0).unwrap();
        capture.app.add_plugin(Chrome);
        let field = capture.app.world_mut().spawn((
            Layout {
                width: Size::Px(32.0),
                height: Size::Px(24.0),
                ..Layout::row()
            },
            Label::new(""),
            TextField,
            Color::rgb(1.0, 1.0, 1.0),
        ));
        capture.app.world_mut().insert_resource(Focus {
            entity: Some(field),
        });
        let mut exporter = Exporter::new().expect("graphics adapter");
        let mut sink = MemSink::default();
        let mut seen = Vec::new();
        sequence
            .render(
                &mut capture,
                &mut exporter,
                27,
                &mut sink,
                |index, _, app| {
                    if index > 0 {
                        seen.push(caret_visible(app.world()));
                    }
                },
            )
            .unwrap();
        seen.push(caret_visible(capture.app.world()));
        assert!(capture.app.world().get::<Caret>(field).is_some());
        assert_eq!(seen.len(), 27);
        for (index, visible) in seen.iter().enumerate() {
            let expect = index <= 12 || index >= 26;
            assert_eq!(*visible, expect, "caret at frame {index}");
        }
    }

    #[test]
    fn scroll_injection_moves_the_list() {
        let sequence = FrameSequence::new(24.0, 80, 80, 1.0)
            .unwrap()
            .with_max_substep(Duration::ZERO);
        let mut capture = CaptureApp::new(80, 80, 1.0).unwrap();
        capture.app.add_plugin(Shell);
        let list = capture.app.world_mut().spawn((
            Layout {
                width: Size::Px(80.0),
                height: Size::Px(40.0),
                ..Layout::column()
            },
            Scroll::default(),
            Color::rgb(0.9, 0.9, 0.92),
        ));
        for shade in 0..6 {
            let row = capture.app.world_mut().spawn((
                Layout {
                    width: Size::Px(80.0),
                    height: Size::Px(30.0),
                    ..Layout::row()
                },
                Color::rgb(0.2, 0.3, 0.2 + shade as f32 * 0.1),
            ));
            set_parent(capture.app.world_mut(), row, list);
        }
        let mut exporter = Exporter::new().expect("graphics adapter");
        let mut sink = MemSink::default();
        sequence
            .render(
                &mut capture,
                &mut exporter,
                2,
                &mut sink,
                |index, _, app| {
                    if index != 1 {
                        return;
                    }
                    let rect = app.world().get::<rndr_core::Rect>(list).unwrap();
                    let pointer = Pointer {
                        position: [rect.x + 4.0, rect.y + 4.0],
                        ..Pointer::default()
                    };
                    let input = app.world_mut().resource_mut::<Input>().unwrap();
                    input.set_pointer(pointer);
                    input.push_scroll([0.0, -36.0]);
                },
            )
            .unwrap();
        let offset = capture.app.world().get::<Scroll>(list).unwrap().offset;
        assert_eq!(offset[1], -36.0);
    }

    #[test]
    fn reduced_motion_keeps_the_caret_visible() {
        let sequence = FrameSequence::new(24.0, 32, 24, 1.0)
            .unwrap()
            .with_max_substep(Duration::ZERO);
        let mut capture = CaptureApp::new(32, 24, 1.0).unwrap();
        capture.app.add_plugin(Chrome);
        publish_system_appearance(
            capture.app.world_mut(),
            SystemAppearance {
                reduced_motion: true,
                ..SystemAppearance::default()
            },
        );
        let field = capture.app.world_mut().spawn((
            Layout {
                width: Size::Px(32.0),
                height: Size::Px(24.0),
                ..Layout::row()
            },
            Label::new("a"),
            TextField,
        ));
        capture.app.world_mut().insert_resource(Focus {
            entity: Some(field),
        });
        let mut exporter = Exporter::new().expect("graphics adapter");
        let mut sink = MemSink::default();
        sequence
            .render(&mut capture, &mut exporter, 20, &mut sink, |_, _, _| {})
            .unwrap();
        assert!(caret_visible(capture.app.world()));
    }

    struct GpuCount {
        frames: u32,
        format: Option<wgpu::TextureFormat>,
    }

    impl GpuFrameSink for GpuCount {
        fn write_gpu_frame(
            &mut self,
            _index: u64,
            _time: Duration,
            texture: &crate::FrameTexture,
            exporter: &mut Exporter,
        ) -> Result<(), SequenceError> {
            self.frames += 1;
            self.format = Some(texture.format);
            let image = exporter
                .read_frame_texture(texture)
                .map_err(SequenceError::Export)?;
            assert_eq!(image.width, texture.width);
            assert!(!image.rgba.is_empty());
            Ok(())
        }
    }

    #[test]
    fn render_textures_hands_each_frame_to_the_sink() {
        let sequence = FrameSequence::new(24.0, 32, 24, 1.0)
            .unwrap()
            .with_max_substep(Duration::ZERO);
        let mut capture = CaptureApp::new(32, 24, 1.0).unwrap();
        solid(&mut capture);
        let mut exporter = Exporter::new().expect("graphics adapter");
        let mut sink = GpuCount {
            frames: 0,
            format: None,
        };
        sequence
            .render_textures(&mut capture, &mut exporter, 2, &mut sink, |_, _, _| {})
            .unwrap();
        assert_eq!(sink.frames, 2);
        assert!(matches!(
            sink.format,
            Some(wgpu::TextureFormat::Rgba8UnormSrgb | wgpu::TextureFormat::Rgba8Unorm)
        ));
        let _ = exporter.device();
        let _ = exporter.queue();
    }

    #[test]
    fn render_projected_posts_before_the_sink() {
        use crate::post::PostChain;
        use crate::stage::{Camera, ProjectedQuad, Stage};
        use glam::Vec3;

        let sequence = FrameSequence::new(24.0, 32, 32, 1.0)
            .unwrap()
            .with_format(FrameFormat::Linear16)
            .with_max_substep(Duration::ZERO);
        let mut capture = CaptureApp::new(32, 32, 1.0).unwrap();
        solid(&mut capture);
        let mut exporter = Exporter::new().expect("graphics adapter");
        let mut stage = Stage::new(16, 16).unwrap().with_samples(1);
        let mut post = PostChain::new(16, 16).unwrap();
        let mut sink = MemSink::default();
        fn camera() -> Camera {
            Camera::new(
                Camera::orthographic(-1.0, 1.0, -1.0, 1.0, 0.1, 10.0),
                Camera::look_at(Vec3::new(0.0, 0.0, 2.0), Vec3::ZERO, Vec3::Y),
            )
        }
        sequence
            .render_projected(
                &mut capture,
                &mut exporter,
                2,
                &mut stage,
                &mut post,
                |_index, _time, texture, _app| {
                    (camera(), vec![ProjectedQuad::facing(2.0, 2.0, texture)])
                },
                &mut sink,
                |_, _, _| {},
            )
            .unwrap();
        assert_eq!(sink.0.len(), 2);
        assert_eq!(sink.0[0].width, 16);
        assert_eq!(sink.0[1].height, 16);

        let srgb = FrameSequence::new(24.0, 32, 32, 1.0).unwrap();
        let err = srgb
            .render_projected(
                &mut capture,
                &mut exporter,
                1,
                &mut stage,
                &mut post,
                |_, _, texture, _| (camera(), vec![ProjectedQuad::facing(2.0, 2.0, texture)]),
                &mut sink,
                |_, _, _| {},
            )
            .unwrap_err();
        assert!(matches!(err, SequenceError::Export(ExportError::Format)));

        let mut big = PostChain::new(32, 32).unwrap();
        let err = sequence
            .render_projected(
                &mut capture,
                &mut exporter,
                1,
                &mut stage,
                &mut big,
                |_, _, texture, _| (camera(), vec![ProjectedQuad::facing(2.0, 2.0, texture)]),
                &mut sink,
                |_, _, _| {},
            )
            .unwrap_err();
        assert!(matches!(
            err,
            SequenceError::Export(ExportError::Mismatch { .. })
        ));
    }
}
