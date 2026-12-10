//! Work around RNDR 0.9.0's first-paint dependency on a hidden Win32 window.
use rndr_core::World;
use rndr_render::{NativeHost, NativeHostContext, StartupTrace};
use std::time::Duration;

pub(crate) struct StartupHost {
    inner: Box<dyn NativeHost>,
    checked: bool,
    trace: bool,
    logged_present: bool,
}

impl StartupHost {
    pub(crate) fn new(inner: Box<dyn NativeHost>) -> Self {
        Self {
            inner,
            checked: false,
            trace: std::env::var_os("MEDOUSA_WINDOWS_STARTUP_TRACE").is_some_and(|v| v == "1"),
            logged_present: false,
        }
    }
}

impl NativeHost for StartupHost {
    fn frame(&mut self, world: &mut World, context: NativeHostContext<'_>) -> Option<Duration> {
        if let Some(startup) = world.resource::<StartupTrace>() {
            if !self.checked {
                if let Some(ready) = startup.device_ready {
                    self.checked = true;
                    let native_visible = context.window.is_visible();
                    let app_visible = rndr_core::window::is_visible(world);
                    if self.trace {
                        eprintln!(
                            "Windows startup: window={:?}, GPU={ready:?}, app_visible={app_visible}, native_visible={native_visible:?}, first_present={:?}",
                            startup.window_ready, startup.first_present
                        );
                    }
                    // On Win32, Winit requests WM_PAINT, which can be starved
                    // while the window is hidden. RNDR normally reveals it
                    // inside that first redraw. After device init, break that
                    // cycle once for a window meant to be shown. Leave all
                    // subsequent hide/show decisions to RNDR.
                    if app_visible && native_visible == Some(false) {
                        context.window.set_visible(true);
                        context.request_redraw();
                    }
                }
            }
            if self.trace && !self.logged_present {
                if let Some(present) = startup.first_present {
                    eprintln!("Windows startup: first successful present={present:?}");
                    self.logged_present = true;
                }
            }
        }
        self.inner.frame(world, context)
    }

    fn detach(&mut self, world: &mut World) {
        self.inner.detach(world);
    }
}
