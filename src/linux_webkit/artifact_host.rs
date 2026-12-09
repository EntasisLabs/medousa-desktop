//! Isolated artifact guest lifecycle, using the same viewer identity and fences
//! as the macOS host. Native GTK children yield to overlapping RNDR popups.
use super::*;
use crate::linux_webkit::{Preview, PreviewState};
use rndr_render::{NativeHost, NativeHostContext};
use std::time::Duration;

#[derive(Default)]
pub struct Host {
    nonce: Option<u64>,
    preview: Option<Preview>,
}
impl NativeHost for Host {
    fn frame(&mut self, world: &mut World, c: NativeHostContext<'_>) -> Option<Duration> {
        let had_viewer = world
            .resource::<State>()
            .is_some_and(|s| s.viewer.is_some());
        tick(world);
        let Some(v) = world.resource::<State>().and_then(|s| s.viewer.as_ref()) else {
            self.preview = None;
            self.nonce = None;
            if had_viewer {
                c.request_redraw();
            }
            return None;
        };
        if self.nonce != Some(v.nonce) {
            self.preview = None;
            self.nonce = None;
        }
        let html = v.html.as_deref()?;
        let mut error = None;
        if self.nonce != Some(v.nonce) {
            self.nonce = Some(v.nonce);
            match Preview::attach(c, html) {
                Ok(preview) => self.preview = Some(preview),
                Err(e) => error = Some(e),
            }
        }
        let status = v.status;
        let mut message = "Preparing isolated preview…".to_owned();
        if let Some(preview) = self.preview.as_ref() {
            let rect = if v.inline {
                world.get::<Rect>(v.root).copied()
            } else {
                let scale = c.scale_factor as f32;
                Some(Rect {
                    x: 0.,
                    y: 64.,
                    w: c.physical_size[0] as f32 / scale,
                    h: c.physical_size[1] as f32 / scale - 64.,
                })
            };
            // Hide before pumping GTK: pending input can't reach a covered page.
            let rect = rect.filter(|r| {
                !(v.inline && inline_occluded(world)) && !linux_popup_overlaps(world, *r)
            });
            if preview.escape() && !v.inline {
                self.preview = None;
                self.nonce = None;
                close(world);
                c.request_redraw();
                return None;
            }
            match preview.phase() {
                PreviewState::Ready => {
                    preview.placement(rect, c);
                    message.clear();
                }
                PreviewState::Preparing => {
                    preview.placement(None, c);
                }
                PreviewState::Failed => {
                    self.preview = None;
                    error = Some("WebKit isolation preflight or document load failed");
                }
            }
        } else if error.is_none() {
            return None;
        }
        if let Some(error) = error {
            message = format!("Preview unavailable · {error}");
        }
        if let Some(label) = world.get_mut::<Label>(status)
            && label.text != message
        {
            label.text = message;
            c.request_redraw();
        }
        self.preview.is_some().then_some(Duration::from_millis(16))
    }
    fn detach(&mut self, world: &mut World) {
        self.preview = None;
        self.nonce = None;
        close(world);
    }
}
