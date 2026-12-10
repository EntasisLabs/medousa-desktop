//! Rust ownership boundary for the GTK/WebKitGTK event-loop adapter.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rndr_core::Rect;
use rndr_render::NativeHostContext;
use std::ffi::{CStr, CString, c_char, c_int, c_ulong, c_void};
use std::{ptr::NonNull, rc::Rc};

unsafe extern "C" {
    fn md_guest_new(parent: c_ulong, html: *const c_char) -> *mut c_void;
    fn md_guest_drop(g: *mut c_void);
    fn md_guest_pump();
    fn md_guest_show(g: *mut c_void, x: c_int, y: c_int, w: c_int, h: c_int);
    fn md_guest_scale(g: *mut c_void) -> c_int;
    fn md_guest_phase(g: *mut c_void) -> c_int;
    fn md_guest_escape(g: *mut c_void) -> c_int;
    fn md_guest_focus(g: *mut c_void) -> c_int;
    fn md_guest_load(g: *mut c_void) -> c_int;
    fn md_guest_uri(g: *mut c_void) -> *const c_char;
    fn md_guest_title(g: *mut c_void) -> *const c_char;
    fn md_guest_back(g: *mut c_void) -> c_int;
    fn md_guest_forward(g: *mut c_void) -> c_int;
    fn md_guest_opened(g: *mut c_void) -> *mut c_char;
    fn md_guest_free(s: *mut c_char);
    fn md_guest_navigate(g: *mut c_void, uri: *const c_char);
    fn md_guest_action(g: *mut c_void, action: c_int);
    fn md_guest_zoom(g: *mut c_void, zoom: f64);
    fn md_guest_find(g: *mut c_void, text: *const c_char, back: c_int);
    fn md_guest_found(g: *mut c_void) -> c_int;
    fn md_guest_sought(g: *mut c_void) -> *const c_char;
}

/// Sole owner of a C guest. Each call is synchronous on the NativeHost thread;
/// no borrowed GLib/WebKit string or RNDR window handle escapes the call.
struct Guest(NonNull<c_void>, std::marker::PhantomData<Rc<()>>);
impl Guest {
    fn attach(window: &impl HasWindowHandle, html: Option<&str>) -> Result<Self, &'static str> {
        let handle = window
            .window_handle()
            .map_err(|_| "missing window handle")?;
        let xid = match handle.as_raw() {
            RawWindowHandle::Xlib(h) => h.window,
            RawWindowHandle::Xcb(h) => h.window.get().into(),
            _ => return Err("native Linux web views require an X11 window"),
        };
        let html = html
            .map(CString::new)
            .transpose()
            .map_err(|_| "invalid HTML (NUL byte)")?;
        let source = html.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        // C takes its own source copy and registers callbacks against this guest.
        NonNull::new(unsafe { md_guest_new(xid, source) })
            .map(|ptr| Self(ptr, std::marker::PhantomData))
            .ok_or("could not initialize a sandboxed WebKitGTK view")
    }
    fn raw(&self) -> *mut c_void {
        self.0.as_ptr()
    }
    fn placement(&self, bounds: Option<Rect>, c: NativeHostContext<'_>) {
        let scale = unsafe { md_guest_scale(self.raw()) }.max(1) as f64;
        let r = bounds.filter(|r| c.visible && [r.x, r.y, r.w, r.h].iter().all(|v| v.is_finite()));
        let (x, y, w, h) = if let Some(r) = r {
            let point = |v: f32| f64::from(v) * c.scale_factor / scale;
            let x = point(r.x).ceil().max(0.) as i32;
            let y = point(r.y).ceil().max(0.) as i32;
            let right = point(r.x + r.w)
                .floor()
                .min(f64::from(c.physical_size[0]) / scale) as i32;
            let bottom = point(r.y + r.h)
                .floor()
                .min(f64::from(c.physical_size[1]) / scale) as i32;
            (x, y, right.saturating_sub(x), bottom.saturating_sub(y))
        } else {
            (0, 0, 0, 0)
        };
        unsafe { md_guest_show(self.raw(), x, y, w, h) }
    }
    fn string(&self, get: unsafe extern "C" fn(*mut c_void) -> *const c_char) -> String {
        unsafe { copy_string(get(self.raw())) }
    }
}
impl Drop for Guest {
    fn drop(&mut self) {
        unsafe { md_guest_drop(self.raw()) }
    }
}
unsafe fn copy_string(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}
pub fn pump() {
    unsafe { md_guest_pump() }
}

#[derive(Clone, Copy, PartialEq)]
pub enum LoadOutcome {
    Loading,
    Finished,
    Failed,
    Stopped,
}
#[derive(Clone, PartialEq)]
pub struct Navigation {
    pub url: String,
    pub title: String,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub load: LoadOutcome,
}
pub enum BrowserEvent {
    Navigation(Navigation),
    Found { text: String, found: bool },
    Focused(bool),
    NewWindow { url: String },
}

pub struct Browser {
    guest: Guest,
    last: Option<Navigation>,
}
impl Browser {
    pub fn attach(window: &impl HasWindowHandle) -> Result<Self, &'static str> {
        Ok(Self {
            guest: Guest::attach(window, None)?,
            last: None,
        })
    }
    pub fn placement(&self, bounds: Option<Rect>, c: NativeHostContext<'_>) {
        self.guest.placement(bounds, c);
    }
    pub fn navigate(&self, url: &str) -> Result<(), &'static str> {
        let url = CString::new(url).map_err(|_| "invalid address")?;
        unsafe {
            md_guest_navigate(self.guest.raw(), url.as_ptr());
        }
        Ok(())
    }
    pub fn back(&self) -> Result<(), &'static str> {
        self.action(1);
        Ok(())
    }
    pub fn forward(&self) -> Result<(), &'static str> {
        self.action(2);
        Ok(())
    }
    pub fn reload(&self) -> Result<(), &'static str> {
        self.action(3);
        Ok(())
    }
    pub fn stop(&self) {
        self.action(4);
    }
    fn action(&self, action: c_int) {
        unsafe { md_guest_action(self.guest.raw(), action) }
    }
    pub fn set_zoom(&self, zoom: f64) -> Result<(), &'static str> {
        unsafe { md_guest_zoom(self.guest.raw(), zoom) };
        Ok(())
    }
    pub fn find(&self, text: &str, back: bool) -> Result<(), &'static str> {
        let text = CString::new(text).map_err(|_| "invalid search")?;
        unsafe { md_guest_find(self.guest.raw(), text.as_ptr(), back.into()) };
        Ok(())
    }
    pub fn frame(&mut self) -> Vec<BrowserEvent> {
        let g = self.guest.raw();
        let mut events = Vec::new();
        let url = self.guest.string(md_guest_uri);
        let load = match unsafe { md_guest_load(g) } {
            1 => LoadOutcome::Loading,
            2 => LoadOutcome::Finished,
            3 => LoadOutcome::Failed,
            4 => LoadOutcome::Stopped,
            _ => LoadOutcome::Loading,
        };
        if !url.is_empty() {
            let nav = Navigation {
                url,
                load,
                title: self.guest.string(md_guest_title),
                can_go_back: unsafe { md_guest_back(g) } != 0,
                can_go_forward: unsafe { md_guest_forward(g) } != 0,
            };
            if self.last.as_ref() != Some(&nav) {
                self.last = Some(nav.clone());
                events.push(BrowserEvent::Navigation(nav));
            }
        }
        let found = unsafe { md_guest_found(g) };
        if found != 0 {
            events.push(BrowserEvent::Found {
                text: self.guest.string(md_guest_sought),
                found: found > 0,
            });
        }
        if unsafe { md_guest_focus(g) } != 0 {
            events.push(BrowserEvent::Focused(true));
        }
        let opened = unsafe { md_guest_opened(g) };
        if !opened.is_null() {
            let url = unsafe { copy_string(opened) };
            unsafe { md_guest_free(opened) };
            events.push(BrowserEvent::NewWindow { url });
        }
        events
    }
}

pub enum PreviewState {
    Preparing,
    Ready,
    Failed,
}
pub struct Preview(Guest);
impl Preview {
    pub fn attach(c: NativeHostContext<'_>, html: &str) -> Result<Self, &'static str> {
        Guest::attach(&c.window, Some(html)).map(Self)
    }
    pub fn phase(&self) -> PreviewState {
        match unsafe { md_guest_phase(self.0.raw()) } {
            3 => PreviewState::Ready,
            4 => PreviewState::Failed,
            _ => PreviewState::Preparing,
        }
    }
    pub fn placement(&self, bounds: Option<Rect>, c: NativeHostContext<'_>) {
        self.0.placement(bounds, c);
    }
    pub fn escape(&self) -> bool {
        unsafe { md_guest_escape(self.0.raw()) != 0 }
    }
}
