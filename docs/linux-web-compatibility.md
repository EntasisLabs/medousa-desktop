# Linux browser and HTML preview compatibility

The results below describe the standalone Linux candidate (`a58e0ad`).

## Display backends

| Backend | Result |
| --- | --- |
| X11 | The x86-64 package passed the private Xvfb smoke, including navigation/history, user-activated new tabs, rejection of a timer-driven popup, and live artifact interaction with no blocked-path requests. |
| XWayland | The same smoke passed with Xwayland 24.1.13 in **rootful** mode inside a private Weston 15.0.1 kiosk. This does not qualify rootless XWayland: Weston's own rootless XWM aborted in `weston_wm_handle_map_request` on `window->frame_id != XCB_WINDOW_NONE` before the browser scenario completed. Test rootless separately on a desktop compositor before claiming support there. |
| Native Wayland | On private Weston 15.0.1, with `DISPLAY` unset, the RNDR shell launched natively, the browser reported that the web view requires an X11 window, and the selected HTML artifact reported “Preview unavailable.” The local fixture received the artifact fetch but no browser page or blocked-resource requests. This is a refusal test, not native web support. |

The blocker is surface ownership, not support for a Wayland app window or a
Wayland WebKit top-level. The pinned `rndr_browser` 0.9.0 Linux implementation
(`src/linux.rs` in the crate) is X11-only for the same reason as our
`src/linux_webkit.rs::Guest::attach`: RNDR/winit (0.31.0-beta.4) and GTK
use different Wayland connections. `wl_subcompositor.get_subsurface` requires
both surface objects on one client connection. GTK 3's
`gdk_wayland_window_get_wl_surface()` exposes its own surface; there is no
supported API to reparent a GTK widget into winit's foreign surface as the
X11 backend does with `gdk_window_reparent()`. An `xdg-foreign` transient
relationship is not an embedded child, and a floating top-level cannot provide
Medousa's clipping, input/keyboard ownership, or popup occlusion guarantees.

Smallest viable native next step: an RNDR proof of concept where GTK owns the
Wayland top-level, embeds the WebKit widget in the same toolkit tree, and RNDR
renders into a sibling GTK-owned surface. Start with a synthetic widget; verify
mount/unmount, resize/scale, hidden input, focus return and popup/modal stacking
on a disposable compositor before attaching any web content. Then port the
browser and artifact policies separately and repeat the fail-closed preflight,
opaque-origin and no-request checks. Do not ship a floating window or disable
sandboxing as a fallback. This is a host API change, not a new handle match.

## Browser-only parity

User-activated HTTP(S) new-window requests from the visible active tab open an
in-app tab. On Linux the tabs share a WebKit context; reapplying WebKit's
sandbox setter after it starts a subprocess aborts the application. The Linux
adapter now sets it only when needed and still checks that it is enabled before
constructing a view. The package smoke verifies the intended tab loads, the
original remains available, and a timer-driven window does not reach its URL.
Artifact preview does not inherit browser popups.

Linux file chooser and download handling remain deny-by-default in **both**
guest types. For browser parity, first add a browser-only pending-intent bridge:
retain `WebKitFileChooserRequest` until explicit selection; defer destination
approval with WebKit 2.40+'s asynchronous `decide-destination`; bind either
intent to the active tab, document and host window. Cancel on occlusion, focus
or tab/document change, dismissal, timeout and teardown. Test accept/cancel and
actual I/O against temporary files and a loopback fixture; ensure artifact guests
never get a chooser or download capability. RNDR's browser crate exposes similar
tokens, but swapping in that backend wholesale is not a substitute for checking
our isolation and lifecycle requirements. App popups still hide the guest on
overlap; don't replace this with a floating layer that can intercept input.

`src/browser.rs` shares tab and navigation state; each platform retains its
own guest adapter and file-transfer policy. `src/artifact_preview.rs` shares
placement and occlusion helpers while keeping the three preview backends
separate. Linux builds the WebKitGTK guest only with `native-browser`.

## Reproduction and distribution

```sh
CARGO_BUILD_JOBS=6 scripts/package-native-linux.sh
scripts/ci/smoke-native-linux.sh \
  target/dist-linux/Medousa-0.1.0-linux-x86_64.tar.gz target/linux-smoke
```

The smoke uses a clean temporary profile and private display/session bus. With
only the second artifact click relocated to an empty part of the fixture on a
scratch copy of the test, the first click still passes and `artifact-blocked`
must fail. For a separate XWayland check, use a private Weston kiosk and a
rootful Xwayland display with its own Xauthority cookie, `-nolisten tcp`, and
`-geometry 1280x900`. Run the smoke's `--session` path with the extracted binary,
a private profile/session bus, and `GDK_BACKEND=x11`; drive keyboard/pointer
input through the private outer Weston window and capture the Xwayland root.
Do not run the inner session smoke against an ordinary login display.

- **ARM64:** the packager accepts `aarch64`, but neither a build nor execution
  has been verified here. Use a native ARM64 Linux runner with WebKitGTK and
  Mesa Vulkan, and smoke the extracted archive before publishing it.
- **System dependencies:** the x86-64 tarball does not vendor GTK 3,
  WebKitGTK 4.1 (minimum WebKitGTK 2.46), their sandbox helpers/policy, X11,
  XKB, Vulkan or the AppIndicator runtime. It is not a distro-neutral binary;
  verify the intended distro with its stock sandbox policy and Mesa/driver.
- **Hosted CI:** only an authorized GitHub Actions run verifies the hosted
  `ubuntu-24.04` runner. A disposable Ubuntu VM can check distro dependencies
  and its own AppArmor behavior, but it is not the hosted runner image.
