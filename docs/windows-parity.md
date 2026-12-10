# Medousa native on Windows (x64)

Use Windows 10/11 with the current Microsoft Edge **Evergreen WebView2 Runtime**
(and a GUI session for launch). The ZIP is unsigned and portable; extract it
and run `medousa-native.exe`. There is no installer, updater, bundled daemon or
WebView2 download. If the Runtime is absent or too old, the app reports failure
in the Web/preview surface; it does not open the default browser on failure.

Build with stable Rust/MSVC and Visual Studio Build Tools (Desktop development
with C++). From the repo, in PowerShell:

```powershell
rustup target add x86_64-pc-windows-msvc
./scripts/package-native-windows.ps1
./scripts/ci/smoke-windows.ps1 -Package target/bundle-windows/medousa-windows-x64.zip -OutputDirectory target/smoke-windows
cargo test --locked --release --target x86_64-pc-windows-msvc --no-default-features --features native-browser --bin medousa-native windows_webview::
```

The smoke requires Python and an interactive, unlocked, disposable desktop (or
an approved RNDR-attached session). It runs the ZIP's executable, verifies the
loopback title and isolated preview readiness, checks the guest pixels in two
window captures, and waits for normal window close. `-SkipScreenshots` records
readiness only if an approved capture is handled separately; a noninteractive
SSH session is not a substitute for an actual GUI session. Outputs are fresh;
refusing existing directories prevents false passes from stale screenshots or
receipts. The workflow uses the same commands and uploads only build artifacts
and synthetic smoke evidence, not a release.

## Security and parity

macOS browser uses public WKWebView with an isolated data store and host-owned
file UI. Its opt-in artifact path additionally uses RNDR's private WebKit policy
and supports inline scripts. RNDR 0.9.0's generic Windows web backend does not
provide the same policy hooks or a Windows artifact sandbox. The Windows host
uses Evergreen WebView2 directly with a separate temporary in-private profile
per guest. The browser allows HTTP(S) navigation without embedded credentials,
denies WebView permissions and external protocol launching, and gives the host
control of downloads and page file picks. Page popups become app tabs only
from a visible tab and WebView2-reported user activation. No host object or
web-message bridge is installed. The explicit **Open in default browser** menu
item remains user-controlled.

Artifacts are **static on Windows**: HTML is allowlisted, inline CSS and data
images are supported, scripts/embedded documents and active links/forms are
not. The preview intercepts requests and supplies exactly one in-memory HTML
response at a unique `.invalid` URL (no filesystem mapping or loopback server
for artifacts). CSP sandbox gives it an opaque origin; normal browser profiles
cannot read it. Preview does not fetch its dependencies, share browser cookies,
or grant device permissions. macOS artifact behavior is unchanged. Windows
HWND guests hide while overlapping host popups/modals are open, rather than
painting transparent RNDR overlays above the page as macOS does.

On a Windows desktop, also verify Windows-specific paths the launch fixture
does not exercise: multi-tab switching and resize/DPI, back/forward/reload and
find, save/cancel download, pick/cancel file upload, hidden tab intent rejection,
inline library preview, and fail-closed behavior if the Runtime is absent.

### Diagnosing portable startup

On Windows, Medousa reveals an initially hidden RNDR 0.9.0 window once its GPU
is ready if the app requested a visible window. This avoids waiting for the
first Win32 paint on a hidden HWND. No renderer dependency is patched. Setting
`MEDOUSA_WINDOWS_STARTUP_TRACE=1` for a launch prints the GPU-ready state and
first successful present to stderr. The package smoke checks a no-argument
launch for a visible, non-minimized, uncloaked Medousa window owned by the exact
process and a successful RNDR present, then runs the browser and preview fixture.
`-SkipScreenshots` still performs those startup and fixture checks.
