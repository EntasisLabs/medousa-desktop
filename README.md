# Medousa for Mac

Medousa is a native Mac client for your Medousa workshop. Chat with your assistant, work with files, query databases, and keep several tools open side by side in one workspace.

[Download for Mac](https://github.com/EntasisLabs/medousa-desktop/releases) · [Workshop setup](https://github.com/EntasisLabs/Medousa/blob/main/docs/guides/getting-started.md) · [Report an issue](https://github.com/EntasisLabs/medousa-desktop/issues)

## Get started

1. On an Apple silicon Mac running macOS 26 or later, download the file ending in `-macos-arm64.zip` from GitHub Releases, unzip it, and move **Medousa.app** to Applications.
2. Open Medousa. On first launch, setup asks where Medousa should work (this Mac or a workshop elsewhere), what you'll use it for, the shape of your first desktop, its look and, optionally, a model provider. Skip it at any time; change any of it later in **Settings**.
3. Open **Chat** to start a conversation or press **⌘K** to jump to a view or action.

If you need a workshop, follow the [Medousa setup guide](https://github.com/EntasisLabs/Medousa/blob/main/docs/guides/getting-started.md).

## What you can do

- **Chat** with your assistant, attach files and images, and follow work and approvals in the conversation.
- **Workspace** keeps chat, terminals, notes, and other destinations open side by side.
- **Code and Notes** browse and edit files on the workshop that owns them. **Reviews** shows Forge changes and review decisions.
- **Data Workbench** browses tables and runs read-only queries against SQLite, SQL Server, and PostgreSQL. Export results as CSV or JSON.
- **Create and Calendar** edit canvas projects and plan your week. **Peers** shows trusted workshops and nearby devices.

[Native workspace guide](https://github.com/EntasisLabs/Medousa/blob/main/docs/guides/native-workspace.md) · [Connecting to workshops](https://github.com/EntasisLabs/Medousa/blob/main/docs/guides/native-workshops.md) · [Data Workbench guide](https://github.com/EntasisLabs/Medousa/blob/main/docs/guides/data-workbench.md)

## When an agent needs an API key

Ask Medousa to request the key securely. Enter it only in the **Secure credential request** card above the composer. Check the workshop, reason and any allowed hosts first. Choose **Deny** if the request looks wrong.

**Save & continue** stores the credential with OpenShell on that workshop. **Use once** holds it in memory for a single Grapheme run. In either case, the agent receives a [one-use grant](https://github.com/EntasisLabs/Medousa/blob/main/docs/guides/secure-credential-handoff.md) and the key stays out of chat.

## Screenshots

To capture the current app, press **⌘K**, search for **Take screenshot**, and choose native, 1.5× native, or 2× native resolution. The picker shows the actual PNG pixel dimensions; oversized options are disabled. RNDR renders the window content at that size, without the command center or OS window decorations, and prompts you to save the PNG locally. Native browser pages and HTML previews cannot be included (switch to an RNDR view first). This does not capture the entire screen or require screen-recording permission.

![Data Workbench showing a sample SQLite schema, SQL editor, and query results](docs/screenshots/data-workbench.png)

| Chat | Code |
| --- | --- |
| ![Chat composer with a sample prompt and response depth controls](docs/screenshots/chat.png) | ![Code editor with a sample TypeScript file and the project explorer](docs/screenshots/code.png) |

## Build from source

For Windows x64 builds and the embedded browser/preview smoke, see the [Windows build guide](docs/windows-parity.md).

Use Rust 1.95 or newer and the macOS developer tools.

```sh
cargo run --locked
```

Run `sh scripts/package-native-macos.sh` to build a local app bundle at `target/bundle/Medousa.app`. It uses an ad-hoc signature for local testing. The lockfile pins RNDR 0.9.0 and the shared crates from Medousa `main`.

<details>
<summary>Release workflow for maintainers</summary>

Run **Actions → macOS release → Run workflow** to build a local-testing ZIP and its SHA-256 checksum. For a public release, set the version in `Cargo.toml`, then push the matching tag, for example `v0.1.0`. The workflow builds for Apple silicon, signs and notarizes the app, and publishes the verified ZIP and checksum to GitHub Releases.

Set these repository Actions secrets for tagged releases:

| Secret | Value |
| --- | --- |
| `APPLE_CERTIFICATE_P12_BASE64` | Base64 of a Developer ID Application certificate and private key exported as a password-protected `.p12` |
| `APPLE_CERTIFICATE_PASSWORD` | Password used to export the `.p12` |
| `APPLE_NOTARY_KEY_P8_BASE64` | Base64 of the App Store Connect team API key file |
| `APPLE_NOTARY_KEY_ID` | App Store Connect key ID |
| `APPLE_NOTARY_ISSUER_ID` | App Store Connect issuer ID |

[Apple signing and notarization documentation](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution/)

</details>

### Linux (X11)

The embedded browser and HTML artifact viewer use system WebKitGTK 4.1 (WebKit
2.46 or newer), GTK 3 and an X11 parent window. Build with Rust 1.95+,
`pkg-config`, a C toolchain and the WebKitGTK, X11 and XKB development packages.
At runtime use a Vulkan-capable driver (Mesa software Vulkan works for the
smoke), WebKitGTK and its sandbox prerequisites, and the AppIndicator runtime
for the tray. A native Wayland window is not supported by these web guests; if
running under XWayland, launch the app with `WAYLAND_DISPLAY` and `WAYLAND_SOCKET`
unset so RNDR selects X11. If WebKit isolation cannot initialize, the app shows
an unavailable state rather than loading an unsandboxed preview.

```sh
scripts/package-native-linux.sh
scripts/ci/smoke-native-linux.sh target/dist-linux/Medousa-*-linux-$(uname -m).tar.gz target/linux-smoke
```

The archive is relocatable, not a universal distro bundle; the host provides
system libraries. The Linux CI job builds and checks it without publishing.
The smoke also needs Xvfb, xauth, xdotool, a private D-Bus session, ImageMagick,
Tesseract (English), and Python 3. It launches the extracted binary with a
fresh profile, captures the private display, and uses only a synthetic HTTP
fixture on loopback; it does not start a Medousa daemon or reuse credentials.

HTML previews use an ephemeral guest with an opaque origin, no workshop bridge,
response-level CSP, and native navigation/permission denials. Unlike macOS,
Linux hides the guest under overlapping app popups instead of compositing them
above it. Browser downloads and file inputs are denied on Linux; no equivalent
of the macOS confirmation flow is offered yet. See the [Linux web compatibility
notes](docs/linux-web-compatibility.md) for display, sandbox, and packaging
verification and remaining gaps.

## License

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE).
