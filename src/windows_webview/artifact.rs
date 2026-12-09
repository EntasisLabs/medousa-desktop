//! Static isolated artifact rendering. Chromium's CSP does not by itself
//! disable script capabilities such as WebRTC; do not enable guest script.
use super::*;
use std::cell::Cell;
use windows::{Win32::UI::Shell::SHCreateMemStream, core::w};

const HEADERS: PCWSTR = w!(
    "Content-Type: text/html; charset=utf-8\r\nContent-Security-Policy: sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\nPermissions-Policy: camera=(), microphone=(), geolocation=(), display-capture=(), clipboard-read=(), clipboard-write=(), fullscreen=(), payment=(), usb=()\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nX-DNS-Prefetch-Control: off"
);

fn static_document(html: &str) -> Result<String> {
    if html.len() > rndr_browser::MAX_ARTIFACT_HTML_BYTES {
        return Err(err("artifact HTML exceeds 2 MiB"));
    }
    // Remove network hints, embedded documents and interactive elements before
    // Chromium sees the source. CSP separately denies fetches and script.
    let body = ammonia::Builder::new()
        .tags(
            [
                "a",
                "abbr",
                "article",
                "aside",
                "b",
                "bdi",
                "bdo",
                "blockquote",
                "br",
                "caption",
                "code",
                "col",
                "colgroup",
                "dd",
                "del",
                "details",
                "dfn",
                "div",
                "dl",
                "dt",
                "em",
                "figcaption",
                "figure",
                "footer",
                "h1",
                "h2",
                "h3",
                "h4",
                "h5",
                "h6",
                "header",
                "hr",
                "i",
                "img",
                "ins",
                "kbd",
                "li",
                "main",
                "mark",
                "ol",
                "p",
                "pre",
                "q",
                "rp",
                "rt",
                "ruby",
                "s",
                "samp",
                "section",
                "small",
                "span",
                "strong",
                "style",
                "sub",
                "summary",
                "sup",
                "table",
                "tbody",
                "td",
                "tfoot",
                "th",
                "thead",
                "time",
                "tr",
                "u",
                "ul",
                "var",
                "wbr",
            ]
            .into_iter()
            .collect(),
        )
        .rm_clean_content_tags(["style"])
        .add_generic_attributes(["id", "class", "style", "role", "aria-label"])
        .rm_tag_attributes("a", ["href", "hreflang"])
        .link_rel(None)
        .url_schemes(["data"].into_iter().collect())
        .url_relative(ammonia::UrlRelative::Deny)
        .clean(html);
    Ok(format!("<!doctype html><meta charset=utf-8>{body}"))
}

pub(crate) struct Preview {
    // Controller must close before View releases the profile and COM STA.
    native: Option<Native>,
    view: View,
    document: Option<String>,
    state: Rc<Cell<rndr_browser::ArtifactState>>,
    failed: Rc<Cell<bool>>,
    deadline: Instant,
}
impl Preview {
    pub(crate) fn attach(parent: &impl HasWindowHandle, html: &str) -> Result<Self> {
        let document = static_document(html)?;
        Ok(Self {
            native: None,
            view: View::attach(parent)?,
            document: Some(document),
            state: Rc::new(Cell::new(rndr_browser::ArtifactState::Preparing)),
            failed: Rc::new(Cell::new(false)),
            deadline: Instant::now() + Duration::from_secs(20),
        })
    }
    pub(crate) fn frame(
        &mut self,
        bounds: Option<rndr_browser::ClientRect>,
        scale: f64,
    ) -> Result<rndr_browser::ArtifactState> {
        use rndr_browser::ArtifactState::*;
        if self.failed.get() || (self.state.get() != Ready && Instant::now() >= self.deadline) {
            self.native = None;
            return Err(err("Isolated WebView2 document failed or timed out"));
        }
        if self.native.is_none()
            && let Some(native) = self.view.take()?
        {
            native.configure(true)?;
            unsafe {
                self.start(&native)?;
            }
            self.state.set(Loading);
            self.native = Some(native);
        }
        if let Some(native) = &self.native {
            native.layout(bounds.filter(|_| self.state.get() == Ready), scale)?;
        }
        Ok(self.state.get())
    }

    unsafe fn start(&mut self, native: &Native) -> Result<()> {
        // .invalid cannot be a public origin. No mapping to disk or HTTP server.
        // Every request is intercepted (including workers), not just this URL.
        let url = format!("https://{}.invalid/artifact", uuid::Uuid::new_v4().simple());
        let mut token = 0;
        let accepted = Rc::new(Cell::new(None));
        let started = accepted.clone();
        let expected = url.clone();
        native.web.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut id = 0;
                    if started.get().is_none()
                        && string(|out| args.Uri(out)).is_ok_and(|uri| uri == expected)
                        && args.NavigationId(&mut id).is_ok()
                    {
                        started.set(Some(id));
                    } else {
                        args.SetCancel(true)?;
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        native.web.add_FrameNavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        native.web.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        native.web.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetCancel(true)?;
                    args.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;

        let env = native.env.clone();
        let denied = env.CreateWebResourceResponse(
            None::<&windows::Win32::System::Com::IStream>,
            403,
            w!("Forbidden"),
            HEADERS,
        )?;
        let expected = url.clone();
        let document = Cell::new(self.document.take());
        let served = Rc::new(Cell::new(false));
        let delivered = served.clone();
        let armed = accepted.clone();
        let failed = self.failed.clone();
        native.web.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    // Default response is installed first. Allocation or inspection
                    // failure must never forward to the underlying network stack.
                    if let Err(e) = args.SetResponse(&denied) {
                        failed.set(true);
                        return Err(e);
                    }
                    let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
                    if armed.get().is_some()
                        && args.ResourceContext(&mut context).is_ok()
                        && context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT
                        && args.Request().is_ok_and(|req| {
                            string(|out| req.Uri(out)).is_ok_and(|uri| uri == expected)
                                && string(|out| req.Method(out)).is_ok_and(|method| method == "GET")
                        })
                        && let Some(html) = document.take()
                    {
                        let sent = SHCreateMemStream(Some(html.as_bytes()))
                            .and_then(|stream| {
                                env.CreateWebResourceResponse(&stream, 200, w!("OK"), HEADERS)
                                    .ok()
                            })
                            .is_some_and(|response| args.SetResponse(&response).is_ok());
                        delivered.set(sent);
                        failed.set(!sent);
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        native
            .web
            .cast::<ICoreWebView2_22>()?
            .AddWebResourceRequestedFilterWithRequestSourceKinds(
                w!("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        let ready = self.state.clone();
        let failed = self.failed.clone();
        native.web.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut id = 0;
                    args.NavigationId(&mut id)?;
                    if accepted.get() == Some(id) {
                        let mut ok = windows::core::BOOL(0);
                        args.IsSuccess(&mut ok)?;
                        if ok.as_bool() && served.get() {
                            ready.set(rndr_browser::ArtifactState::Ready);
                        } else {
                            failed.set(true);
                        }
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        let failed = self.failed.clone();
        native.web.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                failed.set(true);
                Ok(())
            })),
            &mut token,
        )?;
        native.web.Navigate(*wide(&url).as_ref().as_pcwstr())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn static_document_preserves_data_image_and_strips_active_content() {
        let html = static_document(
            r#"<!doctype html><style>body { background: #132840 }</style><h1 style="color: red">Hello</h1>
            <img src="data:image/png;base64,aGVsbG8="><a href="https://example.test">Link</a>
            <script>removed</script><link rel=prefetch href="https://example.test">
            <iframe src="https://example.test"></iframe><input type=file>"#,
        )
        .unwrap();
        assert!(
            html.contains("Hello")
                && html.contains("color:")
                && html.contains("data:image/png")
                && html.contains("#132840")
        );
        for removed in ["example.test", "removed", "<iframe", "<input", "<link"] {
            assert!(!html.contains(removed), "{removed}: {html}");
        }
    }
    #[test]
    fn static_document_rejects_oversize_source() {
        assert!(static_document(&"a".repeat(rndr_browser::MAX_ARTIFACT_HTML_BYTES + 1)).is_err());
    }
}
