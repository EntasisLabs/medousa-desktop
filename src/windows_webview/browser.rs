//! Ordinary web pages, not artifact content. Only the app may accept a native
//! file/download intent. No page messages, host objects or external URI launch.
use super::*;
use rndr_browser::{ClientRect, LoadOutcome, NavigationState};
use std::{cell::Cell, collections::VecDeque, os::windows::ffi::OsStrExt, path::Path};
use windows::core::{BOOL, w};

pub(crate) enum BrowserEvent {
    Navigation(NavigationState),
    Found { text: String, found: bool },
    Focused(bool),
    NewWindow { url: String },
    Download(DownloadIntent),
    FileInput(FileIntent),
    Notice(String),
}
pub(crate) struct DownloadIntent {
    pub token: u64,
    pub suggested_name: String,
}
pub(crate) struct FileIntent {
    pub token: u64,
    pub multiple: bool,
}
struct Download {
    token: u64,
    args: ICoreWebView2DownloadStartingEventArgs,
    deferral: ICoreWebView2Deferral,
    pending: bool,
}
impl Drop for Download {
    fn drop(&mut self) {
        if self.pending {
            unsafe {
                let _ = self.args.SetCancel(true);
                let _ = self.deferral.Complete();
            }
        }
    }
}

#[derive(Default)]
struct Events {
    notes: RefCell<Vec<BrowserEvent>>,
    download: RefCell<Option<Download>>,
    file: Cell<Option<(u64, u64)>>,
    next: Cell<u64>,
    visible: Cell<bool>,
    took_focus: Cell<bool>,
    ready: Cell<bool>,
    failed: Cell<bool>,
    navigation: Cell<Option<u64>>,
    load: Cell<Option<LoadOutcome>>,
    pending_url: RefCell<String>,
    find: RefCell<Option<String>>,
}
impl Events {
    fn token(&self) -> u64 {
        let id = self.next.get().wrapping_add(1);
        self.next.set(id);
        id
    }
    fn retire_intents(&self) {
        let download = self.download.take();
        drop(download);
        self.file.take();
    }
}

pub(crate) struct Browser {
    native: Option<Native>,
    view: View,
    events: Rc<Events>,
    previous: NavigationState,
    pending: VecDeque<crate::browser::Command>,
}
impl Browser {
    pub(crate) fn attach(parent: &impl HasWindowHandle) -> Result<Self> {
        Ok(Self {
            native: None,
            view: View::attach(parent)?,
            events: Rc::default(),
            previous: NavigationState::default(),
            pending: VecDeque::new(),
        })
    }
    pub(crate) fn command(&mut self, cmd: crate::browser::Command) {
        // Last address/zoom/find wins while the controller is initializing.
        if matches!(
            cmd,
            crate::browser::Command::Navigate(_)
                | crate::browser::Command::Find(..)
                | crate::browser::Command::Zoom(_)
        ) {
            self.pending
                .retain(|old| std::mem::discriminant(old) != std::mem::discriminant(&cmd));
        }
        if self.pending.len() < 32 {
            self.pending.push_back(cmd);
        }
    }

    pub(crate) fn frame(
        &mut self,
        bounds: Option<ClientRect>,
        scale: f64,
    ) -> Result<Vec<BrowserEvent>> {
        if self.events.failed.get() {
            return Err(err("WebView2 process or required file policy failed"));
        }
        if self.native.is_none()
            && let Some(native) = self.view.take()?
        {
            native.configure(false)?;
            unsafe {
                wire(&native, &self.events)?;
            }
            self.native = Some(native);
        }
        let Some(native) = &self.native else {
            return Ok(Vec::new());
        };
        if !self.events.ready.get() {
            if Instant::now() >= self.view.deadline {
                return Err(err("WebView2 file policy timed out"));
            }
            return Ok(Vec::new());
        }
        self.events.visible.set(bounds.is_some());
        if bounds.is_none() {
            self.events.retire_intents();
        }
        native.layout(bounds, scale)?;
        while let Some(cmd) = self.pending.pop_front() {
            if let Err(error) = unsafe { self.apply(native, cmd) } {
                self.events
                    .notes
                    .borrow_mut()
                    .push(BrowserEvent::Notice(error.to_string()));
            }
        }
        let mut output = self.events.notes.take();
        if self.events.took_focus.replace(false) && bounds.is_some() {
            output.push(BrowserEvent::Focused(true));
        }
        let load = self.events.load.get().unwrap_or(LoadOutcome::Idle);
        if load != LoadOutcome::Idle {
            let live = NavigationState {
                title: unsafe { string(|out| native.web.DocumentTitle(out)) }.unwrap_or_default(),
                url: if load == LoadOutcome::Loading || load == LoadOutcome::Failed {
                    self.events.pending_url.borrow().clone()
                } else {
                    unsafe { string(|out| native.web.Source(out)) }
                        .ok()
                        .filter(|u| web_url(u))
                        .unwrap_or_else(|| self.events.pending_url.borrow().clone())
                },
                load,
                can_go_back: flag(|out| unsafe { native.web.CanGoBack(out) }),
                can_go_forward: flag(|out| unsafe { native.web.CanGoForward(out) }),
            };
            if live != self.previous {
                self.previous = live.clone();
                output.insert(0, BrowserEvent::Navigation(live));
            }
        }
        Ok(output)
    }

    unsafe fn apply(&self, native: &Native, cmd: crate::browser::Command) -> Result<()> {
        use crate::browser::Command::*;
        match cmd {
            Navigate(url) => {
                if !web_url(&url) {
                    return Err(err("Only HTTP(S) without embedded credentials is allowed"));
                }
                native.web.Navigate(*wide(&url).as_ref().as_pcwstr())?;
            }
            Back => {
                if flag(|out| native.web.CanGoBack(out)) {
                    native.web.GoBack()?;
                }
            }
            Forward => {
                if flag(|out| native.web.CanGoForward(out)) {
                    native.web.GoForward()?;
                }
            }
            Reload => native.web.Reload()?,
            Stop => {
                native.web.Stop()?;
                self.events.load.set(Some(LoadOutcome::Stopped));
            }
            Zoom(zoom) => native.controller.SetZoomFactor(zoom.clamp(0.25, 5.0))?,
            Find(text, back) => {
                let find = native.web.cast::<ICoreWebView2_28>()?.Find()?;
                if text.is_empty() {
                    find.Stop()?;
                    self.events.find.replace(None);
                } else if self.events.find.borrow().as_deref() == Some(&text) {
                    if back {
                        find.FindPrevious()?;
                    } else {
                        find.FindNext()?;
                    }
                } else {
                    let options = native
                        .env
                        .cast::<ICoreWebView2Environment15>()?
                        .CreateFindOptions()?;
                    options.SetFindTerm(*wide(&text).as_ref().as_pcwstr())?;
                    self.events.find.replace(Some(text.clone()));
                    let events = Rc::downgrade(&self.events);
                    let query = find.clone();
                    find.Start(
                        &options,
                        &FindStartCompletedHandler::create(Box::new(move |hr| {
                            if let Some(events) = events.upgrade()
                                && events.find.borrow().as_deref() == Some(&text)
                            {
                                let mut count = 0;
                                let found =
                                    hr.is_ok() && query.MatchCount(&mut count).is_ok() && count > 0;
                                if found && back {
                                    let _ = query.FindPrevious();
                                }
                                events
                                    .notes
                                    .borrow_mut()
                                    .push(BrowserEvent::Found { text, found });
                            }
                            Ok(())
                        })),
                    )?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn cancel_download(&self, token: u64) -> Result<()> {
        drop(self.take_download(token)?);
        Ok(())
    }
    fn take_download(&self, token: u64) -> Result<Download> {
        let mut slot = self.events.download.borrow_mut();
        if slot.as_ref().is_some_and(|d| d.token == token) {
            Ok(slot.take().unwrap())
        } else {
            Err(err("Download intent expired"))
        }
    }
    pub(crate) fn accept_download(&self, token: u64, path: &Path) -> Result<()> {
        let mut slot = self.take_download(token)?;
        let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            slot.args.SetResultFilePath(PCWSTR(path.as_ptr()))?;
            slot.deferral.Complete()?;
        }
        slot.pending = false;
        Ok(())
    }
    pub(crate) fn cancel_file_input(&self, token: u64) -> Result<()> {
        if self.events.file.get().is_some_and(|(id, _)| id == token) {
            self.events.file.take();
        }
        Ok(())
    }
    pub(crate) fn provide_file_input(&self, token: u64, paths: &[PathBuf]) -> Result<()> {
        let (_, node) = self
            .events
            .file
            .take()
            .filter(|(id, _)| *id == token)
            .ok_or_else(|| err("File intent expired"))?;
        if paths.is_empty() {
            return Ok(());
        }
        // CDP's JSON strings are Unicode. Do not silently substitute parts of
        // a filename that Win32 can represent but JSON cannot.
        let paths = paths
            .iter()
            .map(|p| {
                p.to_str()
                    .ok_or_else(|| err("Unsupported filename encoding"))
            })
            .collect::<Result<Vec<_>>>()?;
        let native = self.native.as_ref().ok_or_else(|| err("Browser closed"))?;
        let events = Rc::downgrade(&self.events);
        unsafe {
            cdp(
                &native.web,
                w!("DOM.setFileInputFiles"),
                &serde_json::json!({"files": paths, "backendNodeId": node}).to_string(),
                move |hr, _| {
                    if hr.is_err()
                        && let Some(events) = events.upgrade()
                    {
                        events.notes.borrow_mut().push(BrowserEvent::Notice(
                            "WebView2 did not accept the selected files".into(),
                        ));
                    }
                    Ok(())
                },
            )?;
        }
        Ok(())
    }
}
impl Drop for Browser {
    fn drop(&mut self) {
        self.events.retire_intents();
    }
}

fn flag(f: impl FnOnce(*mut BOOL) -> windows::core::Result<()>) -> bool {
    let mut value = BOOL(0);
    f(&mut value).is_ok() && value.as_bool()
}
fn web_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
    })
}
unsafe fn cdp(
    web: &ICoreWebView2,
    method: PCWSTR,
    args: &str,
    callback: impl FnOnce(windows::core::Result<()>, String) -> windows::core::Result<()> + 'static,
) -> Result<()> {
    web.CallDevToolsProtocolMethod(
        method,
        *wide(args).as_ref().as_pcwstr(),
        &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(callback)),
    )?;
    Ok(())
}

unsafe fn wire(native: &Native, events: &Rc<Events>) -> Result<()> {
    let mut token = 0;
    let web = &native.web;
    let e = events.clone();
    web.add_NavigationStarting(
        &NavigationStartingEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let url = string(|out| args.Uri(out))?;
                if !web_url(&url) {
                    args.SetCancel(true)?;
                    return Ok(());
                }
                let mut id = 0;
                args.NavigationId(&mut id)?;
                e.retire_intents();
                e.find.replace(None);
                e.navigation.set(Some(id));
                e.pending_url.replace(url);
                e.load.set(Some(LoadOutcome::Loading));
            }
            Ok(())
        })),
        &mut token,
    )?;
    web.add_FrameNavigationStarting(
        &NavigationStartingEventHandler::create(Box::new(|_, args| {
            if let Some(args) = args {
                let url = string(|out| args.Uri(out)).unwrap_or_default();
                if !web_url(&url)
                    && !url.starts_with("data:")
                    && !url.starts_with("blob:")
                    && !matches!(url.as_str(), "about:blank" | "about:srcdoc")
                {
                    args.SetCancel(true)?;
                }
            }
            Ok(())
        })),
        &mut token,
    )?;
    let e = events.clone();
    web.add_NavigationCompleted(
        &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut id = 0;
                args.NavigationId(&mut id)?;
                if e.navigation.get() == Some(id) {
                    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN;
                    args.WebErrorStatus(&mut status)?;
                    e.load.set(Some(if flag(|out| args.IsSuccess(out)) {
                        LoadOutcome::Finished
                    } else if status == COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED {
                        LoadOutcome::Stopped
                    } else {
                        LoadOutcome::Failed
                    }));
                }
            }
            Ok(())
        })),
        &mut token,
    )?;
    let e = events.clone();
    web.add_NewWindowRequested(
        &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                args.SetHandled(true)?;
                if e.visible.get() && flag(|out| args.IsUserInitiated(out)) {
                    let url = string(|out| args.Uri(out))?;
                    if web_url(&url) {
                        e.notes.borrow_mut().push(BrowserEvent::NewWindow { url });
                    }
                }
            }
            Ok(())
        })),
        &mut token,
    )?;
    let e = events.clone();
    native.controller.add_GotFocus(
        &FocusChangedEventHandler::create(Box::new(move |_, _| {
            if e.visible.get() {
                e.took_focus.set(true);
            }
            Ok(())
        })),
        &mut token,
    )?;
    let e = events.clone();
    native.controller.add_LostFocus(
        &FocusChangedEventHandler::create(Box::new(move |_, _| {
            // Do not let a queued guest focus event undo a later chrome click.
            e.took_focus.set(false);
            Ok(())
        })),
        &mut token,
    )?;
    let e = events.clone();
    web.add_ProcessFailed(
        &ProcessFailedEventHandler::create(Box::new(move |_, _| {
            e.failed.set(true);
            Ok(())
        })),
        &mut token,
    )?;

    let e = events.clone();
    web.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
        &DownloadStartingEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                args.SetHandled(true)?;
                if !e.visible.get() || e.download.borrow().is_some() {
                    args.SetCancel(true)?;
                } else {
                    let name = string(|out| args.ResultFilePath(out))
                        .ok()
                        .and_then(|path| Path::new(&path).file_name()?.to_str().map(str::to_owned))
                        .unwrap_or_else(|| "download".into());
                    match args.GetDeferral() {
                        Ok(deferral) => {
                            let token = e.token();
                            e.download.replace(Some(Download {
                                token,
                                args,
                                deferral,
                                pending: true,
                            }));
                            e.notes
                                .borrow_mut()
                                .push(BrowserEvent::Download(DownloadIntent {
                                    token,
                                    suggested_name: name,
                                }));
                        }
                        Err(_) => args.SetCancel(true)?,
                    }
                }
            }
            Ok(())
        })),
        &mut token,
    )?;

    let e = events.clone();
    let receiver = web.GetDevToolsProtocolEventReceiver(w!("Page.fileChooserOpened"))?;
    receiver.add_DevToolsProtocolEventReceived(
        &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
            if e.visible.get()
                && e.file.get().is_none()
                && let Some(args) = args
            {
                let json = string(|out| args.ParameterObjectAsJson(out))?;
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&json)
                    && let Some(node) = value["backendNodeId"].as_u64()
                {
                    let token = e.token();
                    e.file.set(Some((token, node)));
                    e.notes
                        .borrow_mut()
                        .push(BrowserEvent::FileInput(FileIntent {
                            token,
                            multiple: value["mode"].as_str() == Some("selectMultiple"),
                        }));
                }
            }
            Ok(())
        })),
        &mut token,
    )?;
    let e = events.clone();
    cdp(
        web,
        w!("Page.setInterceptFileChooserDialog"),
        "{\"enabled\":true}",
        move |hr, _| {
            e.ready.set(hr.is_ok());
            e.failed.set(hr.is_err());
            Ok(())
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn top_level_policy_is_http_only() {
        assert!(web_url("http://127.0.0.1:8080/test"));
        assert!(web_url("https://example.test/page"));
        for url in [
            "file:///a",
            "mailto:test@example.test",
            "data:text/html,hi",
            "https://a:b@example.test",
            "edge://about",
            "about:blank",
        ] {
            assert!(!web_url(url), "{url}");
        }
    }
}
