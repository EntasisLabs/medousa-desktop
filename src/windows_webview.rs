//! UI-thread WebView2 ownership for the two distinct Windows guest policies.
#![allow(unsafe_op_in_unsafe_fn)] // COM calls are confined to the RNDR STA.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::RefCell,
    fmt,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
    },
    core::{Interface, PCWSTR, PWSTR},
};

pub(crate) mod artifact;
pub(crate) mod browser;
pub(crate) mod smoke;

/// Clicking RNDR chrome must move Win32 keyboard focus off the guest HWND.
/// The Winit client mouse handler captures the mouse but does not do this.
/// Child-window clicks never reach this handler, so page inputs keep focus.
pub(crate) struct ChromeFocus(HWND);
impl ChromeFocus {
    pub(crate) fn attach(parent: &impl HasWindowHandle) -> Result<Self> {
        use windows::Win32::UI::Shell::SetWindowSubclass;
        let hwnd = hwnd(parent)?;
        if unsafe { SetWindowSubclass(hwnd, Some(chrome_click), 0, 0) }.as_bool() {
            Ok(Self(hwnd))
        } else {
            Err(err("Could not install browser chrome focus handler"))
        }
    }
}
impl Drop for ChromeFocus {
    fn drop(&mut self) {
        use windows::Win32::UI::Shell::RemoveWindowSubclass;
        unsafe {
            let _ = RemoveWindowSubclass(self.0, Some(chrome_click), 0);
        }
    }
}
unsafe extern "system" fn chrome_click(
    hwnd: HWND,
    message: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
    _: usize,
    _: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::{
        Input::KeyboardAndMouse::{GetActiveWindow, GetFocus, SetFocus},
        Shell::{DefSubclassProc, RemoveWindowSubclass},
        WindowsAndMessaging::{IsChild, WM_LBUTTONDOWN, WM_NCDESTROY},
    };
    if message == WM_LBUTTONDOWN && GetActiveWindow() == hwnd && IsChild(hwnd, GetFocus()).as_bool()
    {
        let _ = SetFocus(Some(hwnd));
    }
    if message == WM_NCDESTROY {
        let _ = RemoveWindowSubclass(hwnd, Some(chrome_click), 0);
    }
    DefSubclassProc(hwnd, message, wparam, lparam)
}

#[derive(Debug)]
pub(crate) struct Error(String);
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        Self(e.to_string())
    }
}
type Result<T> = std::result::Result<T, Error>;
fn err(message: &str) -> Error {
    Error(message.into())
}

fn string(
    get: impl FnOnce(*mut PWSTR) -> windows::core::Result<()>,
) -> windows::core::Result<String> {
    let mut value = PWSTR::null();
    let result = get(&mut value);
    let text = take_pwstr(value);
    result.map(|()| text)
}
fn wide(s: &str) -> CoTaskMemPWSTR<'_> {
    CoTaskMemPWSTR::from(s)
}

#[doc(hidden)]
struct Profile(PathBuf);
impl Drop for Profile {
    fn drop(&mut self) {
        // InPrivate browsing is the isolation boundary; Windows may keep some
        // profile files locked until the runtime's subprocesses have exited.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
struct Sta;
impl Drop for Sta {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

struct Native {
    controller: ICoreWebView2Controller,
    web: ICoreWebView2,
    env: ICoreWebView2Environment,
}
impl Drop for Native {
    fn drop(&mut self) {
        let _ = unsafe { self.controller.Close() };
    }
}

/// No nested message loop. A completion after detach drops its controller
/// immediately; only a live slot can install policy, bounds or content.
struct View {
    slot: Rc<RefCell<Option<Result<Native>>>>,
    deadline: Instant,
    _profile: Rc<Profile>,
    _sta: Rc<Sta>,
}
fn hwnd(parent: &impl HasWindowHandle) -> Result<HWND> {
    let handle = parent
        .window_handle()
        .map_err(|_| err("Windows parent unavailable"))?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return Err(err("Expected Windows HWND"));
    };
    Ok(HWND(handle.hwnd.get() as *mut _))
}
impl View {
    fn attach(parent: &impl HasWindowHandle) -> Result<Self> {
        let hwnd = hwnd(parent)?;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        let sta = Rc::new(Sta);
        let version = string(|out| unsafe {
            GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), out)
        })
        .map_err(|e| {
            Error(format!(
                "Microsoft Edge WebView2 Evergreen Runtime unavailable: {e}"
            ))
        })?;
        if version.is_empty() {
            return Err(err("Microsoft Edge WebView2 Evergreen Runtime unavailable"));
        }
        let profile = Rc::new(Profile(
            std::env::temp_dir().join(format!("medousa-webview-{}", uuid::Uuid::new_v4())),
        ));
        std::fs::create_dir(&profile.0)
            .map_err(|e| Error(format!("Cannot create isolated WebView2 profile: {e}")))?;
        use std::os::windows::ffi::OsStrExt;
        let path: Vec<u16> = profile.0.as_os_str().encode_wide().chain(Some(0)).collect();
        let slot = Rc::new(RefCell::new(None));
        let target = Rc::downgrade(&slot);
        let pending_profile = profile.clone();
        let options = CoreWebView2EnvironmentOptions::default();
        unsafe { options.set_exclusive_user_data_folder_access(true) };
        let options: ICoreWebView2EnvironmentOptions = options.into();
        unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                PCWSTR(path.as_ptr()),
                &options,
                &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |hr, env| {
                    let Some(slot) = target.upgrade() else {
                        return Ok(());
                    };
                    let target = Rc::downgrade(&slot);
                    let pending_profile = pending_profile.clone();
                    let outcome = (|| -> Result<()> {
                        hr?;
                        let env = env.ok_or_else(|| err("WebView2 returned no environment"))?;
                        let env10 = env.cast::<ICoreWebView2Environment10>()?;
                        let options = env10.CreateCoreWebView2ControllerOptions()?;
                        options.SetIsInPrivateModeEnabled(true)?;
                        env10.CreateCoreWebView2ControllerWithOptions(
                            hwnd,
                            &options,
                            &CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                                move |hr, controller| {
                                    let _keep_profile = &pending_profile;
                                    let outcome = (|| -> Result<Native> {
                                        hr?;
                                        let controller = controller.ok_or_else(|| {
                                            err("WebView2 returned no controller")
                                        })?;
                                        let web = match controller.CoreWebView2() {
                                            Ok(web) => web,
                                            Err(e) => {
                                                let _ = controller.Close();
                                                return Err(e.into());
                                            }
                                        };
                                        let native = Native {
                                            controller,
                                            web,
                                            env,
                                        };
                                        native.controller.SetIsVisible(false)?;
                                        Ok(native)
                                    })();
                                    if let Some(slot) = target.upgrade() {
                                        *slot.borrow_mut() = Some(outcome);
                                    }
                                    Ok(())
                                },
                            )),
                        )?;
                        Ok(())
                    })();
                    if let Err(e) = outcome {
                        *slot.borrow_mut() = Some(Err(e));
                    }
                    Ok(())
                })),
            )?;
        }
        Ok(Self {
            slot,
            deadline: Instant::now() + Duration::from_secs(15),
            _profile: profile,
            _sta: sta,
        })
    }
    fn take(&self) -> Result<Option<Native>> {
        match self.slot.borrow_mut().take() {
            Some(result) => result.map(Some),
            None if Instant::now() >= self.deadline => {
                Err(err("WebView2 initialization timed out"))
            }
            None => Ok(None),
        }
    }
}

impl Native {
    fn configure(&self, artifact: bool) -> Result<()> {
        unsafe {
            let settings = self.web.Settings()?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsWebMessageEnabled(false)?;
            settings.SetAreDevToolsEnabled(false)?;
            settings.SetAreDefaultContextMenusEnabled(false)?;
            settings.SetAreDefaultScriptDialogsEnabled(false)?;
            settings.SetIsStatusBarEnabled(false)?;
            settings.SetIsBuiltInErrorPageEnabled(false)?;
            settings.SetIsScriptEnabled(!artifact)?;
            settings
                .cast::<ICoreWebView2Settings3>()?
                .SetAreBrowserAcceleratorKeysEnabled(false)?;
            let s4 = settings.cast::<ICoreWebView2Settings4>()?;
            s4.SetIsGeneralAutofillEnabled(false)?;
            s4.SetIsPasswordAutosaveEnabled(false)?;
            self.controller
                .cast::<ICoreWebView2Controller4>()?
                .SetAllowExternalDrop(false)?;
            let mut token = 0;
            self.web
                .cast::<ICoreWebView2_24>()?
                .add_NotificationReceived(
                    &NotificationReceivedEventHandler::create(Box::new(|_, args| {
                        if let Some(args) = args {
                            args.SetHandled(true)?;
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            self.web.cast::<ICoreWebView2_25>()?.add_SaveAsUIShowing(
                &SaveAsUIShowingEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            self.web
                .cast::<ICoreWebView2_27>()?
                .add_ScreenCaptureStarting(
                    &ScreenCaptureStartingEventHandler::create(Box::new(|_, args| {
                        if let Some(args) = args {
                            args.SetCancel(true)?;
                            args.SetHandled(true)?;
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            self.web.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                        args.cast::<ICoreWebView2PermissionRequestedEventArgs3>()?
                            .SetSavesInProfile(false)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            self.web
                .cast::<ICoreWebView2_18>()?
                .add_LaunchingExternalUriScheme(
                    &LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                        if let Some(args) = args {
                            args.SetCancel(true)?;
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            self.web
                .cast::<ICoreWebView2_10>()?
                .add_BasicAuthenticationRequested(
                    &BasicAuthenticationRequestedEventHandler::create(Box::new(|_, args| {
                        if let Some(args) = args {
                            args.SetCancel(true)?;
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            self.web
                .cast::<ICoreWebView2_5>()?
                .add_ClientCertificateRequested(
                    &ClientCertificateRequestedEventHandler::create(Box::new(|_, args| {
                        if let Some(args) = args {
                            args.SetCancel(true)?;
                            args.SetHandled(true)?;
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
        }
        Ok(())
    }

    fn layout(&self, bounds: Option<rndr_browser::ClientRect>, scale: f64) -> Result<()> {
        unsafe {
            if let Some(r) = bounds.filter(|r| r.width > 0. && r.height > 0.) {
                let px = |value: f32| (value as f64 * scale).round() as i32;
                self.controller.SetBounds(RECT {
                    left: px(r.x),
                    top: px(r.y),
                    right: px(r.x + r.width),
                    bottom: px(r.y + r.height),
                })?;
                self.controller.SetIsVisible(true)?;
            } else {
                self.controller.SetIsVisible(false)?;
            }
        }
        Ok(())
    }
}
