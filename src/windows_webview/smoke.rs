//! Offline launch fixture for the packaged Windows application. It exercises
//! real app surfaces and does not load a daemon connection or saved profile.
use super::hwnd;
use rndr_core::World;
use rndr_render::{NativeHost, NativeHostContext};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{LPARAM, WPARAM},
    UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE},
};

pub(crate) struct Smoke {
    host: crate::browser::Host,
    evidence: PathBuf,
    url: String,
    deadline: Instant,
    step: Step,
}
enum Step {
    Start,
    Browser,
    Chat,
    Preview,
    Closing,
}
impl Smoke {
    pub(crate) fn new(evidence: &Path, url: &str) -> Self {
        Self {
            host: Default::default(),
            evidence: evidence.into(),
            url: url.into(),
            deadline: Instant::now() + Duration::from_secs(45),
            step: Step::Start,
        }
    }
    fn receipt(&self, name: &str, text: &str) -> std::io::Result<()> {
        // The runner only sees a completed file, never a partial receipt.
        let tmp = self.evidence.join(format!("{name}.tmp"));
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, self.evidence.join(name))
    }
    fn finish(&mut self, context: NativeHostContext<'_>, result: Result<(), String>) {
        let result = result.and_then(|()| self.receipt("passed", "browser: loopback page loaded in app\nartifact: Chat presentation card opened in isolated WebView2\n").map_err(|e| e.to_string()));
        if let Err(error) = result {
            eprintln!("Windows launch smoke: {error}");
            let _ = self.receipt("failed", &error);
        }
        self.step = Step::Closing;
        if let Ok(hwnd) = hwnd(&context.window) {
            let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }
}
impl NativeHost for Smoke {
    fn frame(&mut self, world: &mut World, context: NativeHostContext<'_>) -> Option<Duration> {
        if matches!(self.step, Step::Closing) {
            return None;
        }
        self.host.frame(world, context);
        let mut detail = String::new();
        if context.visible {
            match self.step {
                // RNDR may poll the native host against the pending window
                // before the first update runs the app's Startup systems.
                Step::Start if crate::surfaces::rail(world).is_none() => {
                    detail = "Waiting for the app surfaces to mount".into();
                    context.request_redraw();
                }
                Step::Start => {
                    if !crate::browser::open(world, &self.url) {
                        self.finish(context, Err("Could not activate Web surface".into()));
                        return None;
                    }
                    self.step = Step::Browser;
                    context.request_redraw();
                }
                Step::Browser => {
                    let (ready, status) = crate::browser::windows_smoke_state(world, &self.url);
                    detail = status;
                    if ready {
                        if !self.evidence.join("browser").exists()
                            && let Err(e) = self.receipt("browser", &detail)
                        {
                            self.finish(context, Err(e.to_string()));
                            return None;
                        }
                        // Wait for the runner to capture the actual HWND scene.
                        if self.evidence.join("continue-browser").exists() {
                            if let Err(error) = present_chat_artifact(world) {
                                self.finish(context, Err(error));
                                return None;
                            }
                            self.step = Step::Chat;
                            context.request_redraw();
                        }
                    }
                }
                Step::Chat => {
                    match crate::artifact_preview::windows_smoke_open(world) {
                        Ok(()) => self.step = Step::Preview,
                        Err(error) if error == "Waiting for Chat artifact card" => detail = error,
                        Err(error) => {
                            self.finish(context, Err(error));
                            return None;
                        }
                    }
                    context.request_redraw();
                }
                Step::Preview => {
                    detail = crate::artifact_preview::windows_smoke_status(world);
                    if detail.is_empty() && !self.evidence.join("artifact").exists() {
                        if let Err(e) = self.receipt("artifact", "isolated static preview ready\n")
                        {
                            self.finish(context, Err(e.to_string()));
                            return None;
                        }
                    }
                    if detail.is_empty() && self.evidence.join("continue-artifact").exists() {
                        self.finish(context, Ok(()));
                        return None;
                    }
                }
                Step::Closing => unreachable!(),
            }
        } else {
            detail = "No visible Windows desktop or zero-area window".into();
        }
        if Instant::now() >= self.deadline
            || detail.starts_with("Browser unavailable")
            || detail.starts_with("Preview unavailable")
        {
            self.finish(
                context,
                Err(format!("Windows GUI readiness check failed: {detail}")),
            );
            return None;
        }
        Some(Duration::from_millis(50))
    }
    fn detach(&mut self, world: &mut World) {
        self.host.detach(world);
    }
}

fn present_chat_artifact(world: &mut World) -> Result<(), String> {
    use medousa_types::{StreamUiArtifact, TurnStreamEnvelopeV3, TurnStreamEventV3};
    crate::surfaces::select(world, crate::surfaces::SurfaceId::Chat);
    let chat = &mut world
        .resource_mut::<crate::ui::Model>()
        .ok_or("Chat not mounted")?
        .chat;
    chat.hydrate("windows-smoke".into(), "".into(), vec![], None)?;
    chat.admitted("smoke-turn".into(), "Open the fixture artifact".into())?;
    chat.apply(
        TurnStreamEnvelopeV3::new(
            "smoke-turn",
            1,
            chrono::Utc::now(),
            TurnStreamEventV3::ArtifactPresented {
                artifact: StreamUiArtifact {
                    artifact_id: "offline-artifact".into(),
                    mime: "text/html".into(),
                    label: "Windows isolated artifact".into(),
                    presentation: "inline".into(),
                    byte_size: None,
                    height_px: None,
                },
            },
        )
        .map_err(|error| error.to_string())?,
    )
}
