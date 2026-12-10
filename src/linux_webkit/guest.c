// GTK and WebKit objects are confined to the RNDR event-loop thread.
#include <gdk/gdkx.h>
#include <gtk/gtk.h>
#include <webkit2/webkit2.h>

#define PREFLIGHT "medousa-preview://document/preflight"
#define DOCUMENT "medousa-preview://document/preview"
#define VERIFIED "medousa-opaque-origin-verified"
#define CSP "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; frame-src 'none'; connect-src 'none'; font-src 'none'; media-src 'none'; object-src 'none'; worker-src 'none'; base-uri 'none'; form-action 'none'"

enum { PREFLIGHT_PENDING = 1, DOCUMENT_PENDING, READY, FAILED };
enum { LOADING = 1, FINISHED, LOAD_FAILED, STOPPED };
typedef struct {
    GtkWidget *widget;
    struct SchemeSlot *scheme;
    WebKitWebView *view;
    GdkWindow *parent;
    WebKitWebContext *context;
    gboolean artifact, visible, focused, focus_event, escape;
    gboolean allowed_navigation, sent_preflight, sent_document;
    int phase, load, found, x, y, w, h;
    gint64 deadline;
    char *html, *opened, *find;
} Guest;

// The WebKit context may outlive a destroyed view while a load unwinds.
struct SchemeSlot { Guest *guest; };

static gboolean web_uri(const char *uri) {
    if (!uri || !(g_str_has_prefix(uri, "http://") || g_str_has_prefix(uri, "https://")))
        return FALSE;
    GUri *parsed = g_uri_parse(uri, G_URI_FLAGS_NONE, NULL);
    gboolean ok = parsed && g_uri_get_host(parsed) && *g_uri_get_host(parsed)
        && !g_uri_get_userinfo(parsed);
    if (parsed) g_uri_unref(parsed);
    return ok;
}

static void serve(WebKitURISchemeRequest *request, gpointer data) {
    Guest *g = ((struct SchemeSlot *)data)->guest;
    const char *uri = webkit_uri_scheme_request_get_uri(request);
    const char *body = NULL;
    if (g && webkit_uri_scheme_request_get_web_view(request) == g->view
        && !g_strcmp0(webkit_uri_scheme_request_get_http_method(request), "GET")) {
        if (!g->sent_preflight && g->phase == PREFLIGHT_PENDING && !g_strcmp0(uri, PREFLIGHT)) {
            g->sent_preflight = TRUE;
            body = "<!doctype html><script>try { let blocked = false; try { void localStorage } catch(e) { blocked = e.name === 'SecurityError' } if (self.origin === 'null' && blocked) document.title='" VERIFIED "'; } catch(e) {}</script>";
        } else if (!g->sent_document && g->phase == DOCUMENT_PENDING && !g_strcmp0(uri, DOCUMENT)) {
            g->sent_document = TRUE;
            body = g->html;
        }
    }
    if (!body) {
        GError *error = g_error_new_literal(G_IO_ERROR, G_IO_ERROR_PERMISSION_DENIED, "Preview resource denied");
        webkit_uri_scheme_request_finish_error(request, error);
        g_error_free(error);
        return;
    }
    gsize len = strlen(body);
    GInputStream *stream = g_memory_input_stream_new_from_data(g_strdup(body), len, g_free);
    WebKitURISchemeResponse *response = webkit_uri_scheme_response_new(stream, len);
    webkit_uri_scheme_response_set_content_type(response, "text/html; charset=utf-8");
    webkit_uri_scheme_response_set_status(response, 200, NULL);
    SoupMessageHeaders *headers = soup_message_headers_new(SOUP_MESSAGE_HEADERS_RESPONSE);
    soup_message_headers_append(headers, "Content-Security-Policy", CSP);
    soup_message_headers_append(headers, "Cache-Control", "no-store");
    soup_message_headers_append(headers, "Referrer-Policy", "no-referrer");
    soup_message_headers_append(headers, "X-DNS-Prefetch-Control", "off");
    soup_message_headers_append(headers, "Permissions-Policy",
        "camera=(), microphone=(), geolocation=(), display-capture=(), clipboard-read=(), clipboard-write=(), fullscreen=(), payment=(), usb=()");
    webkit_uri_scheme_response_set_http_headers(response, headers); // transfer full
    webkit_uri_scheme_request_finish_with_response(request, response);
    g_object_unref(response);
    g_object_unref(stream);
}

static gboolean decide(WebKitWebView *view, WebKitPolicyDecision *decision,
                       WebKitPolicyDecisionType type, Guest *g) {
    (void)view;
    gboolean allow = FALSE;
    if (type == WEBKIT_POLICY_DECISION_TYPE_RESPONSE) {
        WebKitResponsePolicyDecision *r = WEBKIT_RESPONSE_POLICY_DECISION(decision);
        const char *uri = webkit_uri_response_get_uri(webkit_response_policy_decision_get_response(r));
        allow = webkit_response_policy_decision_is_mime_type_supported(r) &&
            (g->artifact ? ((!g_strcmp0(uri, PREFLIGHT) && g->phase == PREFLIGHT_PENDING)
                            || (!g_strcmp0(uri, DOCUMENT) && g->phase == DOCUMENT_PENDING)) : web_uri(uri));
    } else {
        WebKitNavigationAction *a = webkit_navigation_policy_decision_get_navigation_action(
            WEBKIT_NAVIGATION_POLICY_DECISION(decision));
        const char *uri = webkit_uri_request_get_uri(webkit_navigation_action_get_request(a));
        if (g->artifact) {
            allow = type == WEBKIT_POLICY_DECISION_TYPE_NAVIGATION_ACTION && g->allowed_navigation &&
                ((!g_strcmp0(uri, PREFLIGHT) && g->phase == PREFLIGHT_PENDING)
                 || (!g_strcmp0(uri, DOCUMENT) && g->phase == DOCUMENT_PENDING));
            if (allow) g->allowed_navigation = FALSE;
        } else if (web_uri(uri)) {
            allow = type == WEBKIT_POLICY_DECISION_TYPE_NAVIGATION_ACTION;
            if (!allow && g->visible && webkit_navigation_action_is_user_gesture(a) && !g->opened)
                g->opened = g_strdup(uri);
        }
    }
    if (allow) webkit_policy_decision_use(decision);
    else webkit_policy_decision_ignore(decision);
    return TRUE;
}

static GtkWidget *create(WebKitWebView *view, WebKitNavigationAction *a, Guest *g) {
    (void)view;
    const char *uri = webkit_uri_request_get_uri(webkit_navigation_action_get_request(a));
    if (!g->artifact && g->visible && webkit_navigation_action_is_user_gesture(a)
        && web_uri(uri) && !g->opened)
        g->opened = g_strdup(uri);
    return NULL;
}

static gboolean permission(WebKitWebView *view, WebKitPermissionRequest *request, Guest *g) {
    (void)view; (void)g;
    webkit_permission_request_deny(request);
    return TRUE;
}
static gboolean file_chooser(WebKitWebView *view, WebKitFileChooserRequest *request, Guest *g) {
    (void)view; (void)g;
    webkit_file_chooser_request_cancel(request);
    return TRUE;
}
static gboolean script_dialog(WebKitWebView *view, WebKitScriptDialog *dialog, Guest *g) {
    (void)view; (void)dialog; (void)g;
    return TRUE; // no nested native dialog, including from a background tab
}
static gboolean authenticate(WebKitWebView *view, WebKitAuthenticationRequest *request, Guest *g) {
    (void)view; (void)g;
    webkit_authentication_request_cancel(request);
    return TRUE;
}
static gboolean print_request(WebKitWebView *view, WebKitPrintOperation *op, Guest *g) {
    (void)view; (void)op; (void)g;
    return TRUE;
}
static gboolean notification(WebKitWebView *view, WebKitNotification *n, Guest *g) {
    (void)view; (void)n; (void)g;
    return TRUE;
}
static void download(WebKitWebContext *context, WebKitDownload *request, Guest *g) {
    (void)context; (void)g;
    webkit_download_cancel(request);
}
static gboolean menu(WebKitWebView *view, WebKitContextMenu *m, GdkEvent *event,
                     WebKitHitTestResult *hit, Guest *g) {
    (void)view; (void)m; (void)event; (void)hit; (void)g;
    return TRUE;
}
static void load_changed(WebKitWebView *view, WebKitLoadEvent event, Guest *g) {
    (void)view;
    if (event == WEBKIT_LOAD_STARTED) g->load = LOADING;
    if (event == WEBKIT_LOAD_FINISHED && g->load == LOADING) g->load = FINISHED;
}
static gboolean load_failed(WebKitWebView *view, WebKitLoadEvent event, const char *uri, GError *e, Guest *g) {
    (void)view; (void)event; (void)uri;
    if (g_error_matches(e, WEBKIT_NETWORK_ERROR, WEBKIT_NETWORK_ERROR_CANCELLED)
        || g_error_matches(e, WEBKIT_POLICY_ERROR, WEBKIT_POLICY_ERROR_FRAME_LOAD_INTERRUPTED_BY_POLICY_CHANGE))
        return TRUE;
    g->load = LOAD_FAILED;
    if (g->artifact) g->phase = FAILED;
    return TRUE; // no engine error document
}
static void terminated(WebKitWebView *view, WebKitWebProcessTerminationReason reason, Guest *g) {
    (void)view; (void)reason;
    g->load = LOAD_FAILED;
    if (g->artifact) g->phase = FAILED;
}
static void found(WebKitFindController *controller, guint count, Guest *g) {
    (void)controller;
    g->found = count ? 1 : -1;
}
static void not_found(WebKitFindController *controller, Guest *g) {
    (void)controller;
    g->found = -1;
}

static void focus_parent(Guest *g) {
    if (g->focused && !gdk_window_is_destroyed(g->parent)) {
        // Never steal focus back from a different top-level window.
        GdkDisplay *display = gdk_window_get_display(g->parent);
        Display *xd = gdk_x11_display_get_xdisplay(display);
        Window focused;
        int revert;
        XGetInputFocus(xd, &focused, &revert);
        if (focused == gdk_x11_window_get_xid(gtk_widget_get_window(g->widget)))
            gdk_window_focus(g->parent, GDK_CURRENT_TIME);
    }
    g->focused = FALSE;
}
static gboolean button(GtkWidget *widget, GdkEventButton *event, Guest *g) {
    (void)widget;
    if (g->artifact && event->button != 1) return TRUE; // no primary-selection paste
    if (g->visible) {
        gdk_window_focus(gtk_widget_get_window(g->widget), event->time);
        gtk_widget_grab_focus(GTK_WIDGET(g->view));
        g->focused = TRUE;
        g->focus_event = TRUE;
    }
    return FALSE;
}
static gboolean key(GtkWidget *widget, GdkEventKey *e, Guest *g) {
    (void)widget;
    if (e->keyval == GDK_KEY_Escape) {
        g->escape = TRUE;
        focus_parent(g);
        return TRUE;
    }
    if (!g->artifact) return FALSE;
    // Disable platform clipboard shortcuts, including Ctrl+Insert/Shift+Insert.
    guint k = gdk_keyval_to_lower(e->keyval);
    return (e->state & GDK_CONTROL_MASK && (k == GDK_KEY_v || k == GDK_KEY_c || k == GDK_KEY_x || k == GDK_KEY_Insert))
        || (e->state & GDK_SHIFT_MASK && (k == GDK_KEY_Insert || k == GDK_KEY_Delete));
}

static gboolean artifact_settings(WebKitSettings *s) {
    webkit_settings_set_enable_webrtc(s, FALSE);
    webkit_settings_set_enable_media(s, FALSE);
    webkit_settings_set_enable_media_stream(s, FALSE);
    webkit_settings_set_enable_html5_database(s, FALSE);
    webkit_settings_set_javascript_can_access_clipboard(s, FALSE);
    const char *names[] = {"LinkPreconnect", "LinkDNSPrefetch", "AsyncClipboardAPI", "DOMPasteAllowed", "FileSystem",
        "LinkPreconnectEarlyHints", "LinkPrefetch", "SpeculationRulesPrefetch", "WebTransport", "FileSystemWritableStream"};
    WebKitFeatureList *list = webkit_settings_get_all_features();
    guint seen = 0;
    for (gsize i = 0; i < webkit_feature_list_get_length(list); i++) {
        WebKitFeature *f = webkit_feature_list_get(list, i);
        for (guint j = 0; j < G_N_ELEMENTS(names); j++) {
            if (g_strcmp0(webkit_feature_get_identifier(f), names[j])) continue;
            webkit_settings_set_feature_enabled(s, f, FALSE);
            if (!webkit_settings_get_feature_enabled(s, f)) seen |= 1u << j;
            else { webkit_feature_list_unref(list); return FALSE; }
        }
    }
    webkit_feature_list_unref(list);
    // These first five gates must explicitly exist. The later feature flags
    // are version-dependent; whenever exposed they must be disabled as well.
    return (seen & 31u) == 31u && !webkit_settings_get_enable_webrtc(s)
        && !webkit_settings_get_enable_media(s) && !webkit_settings_get_enable_media_stream(s)
        && !webkit_settings_get_javascript_can_access_clipboard(s);
}

static gboolean suppress_drop(GtkWidget *view, GdkDragContext *ctx, gint x, gint y, guint time, Guest *g) {
    (void)x; (void)y; (void)g;
    g_signal_stop_emission_by_name(view, "drag-drop");
    gtk_drag_finish(ctx, FALSE, FALSE, time);
    return TRUE;
}

Guest *md_guest_new(unsigned long parent, const char *html) {
    // Do not accept WebKit's documented sandbox override.
    if (g_getenv("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS")) return NULL;
    if (!gdk_display_get_default()) gdk_set_allowed_backends("x11");
    if (!gtk_init_check(NULL, NULL)) return NULL;
    GdkDisplay *display = gdk_display_get_default();
    if (!GDK_IS_X11_DISPLAY(display)) return NULL;
    GdkWindow *foreign = gdk_x11_window_foreign_new_for_display(display, parent);
    if (!foreign) return NULL;
    WebKitSettings *settings = webkit_settings_new();
    webkit_settings_set_enable_fullscreen(settings, FALSE);
    webkit_settings_set_javascript_can_open_windows_automatically(settings, FALSE);
    if (html && !artifact_settings(settings)) {
        g_object_unref(settings);
        g_object_unref(foreign);
        return NULL;
    }
    WebKitWebContext *context = html ? webkit_web_context_new_ephemeral() : g_object_ref(webkit_web_context_get_default());
    // Browser tabs share the ordinary context. WebKit forbids even a repeat
    // of the setter after that context has launched a subprocess.
    if (!webkit_web_context_get_sandbox_enabled(context))
        webkit_web_context_set_sandbox_enabled(context, TRUE);
    if (!webkit_web_context_get_sandbox_enabled(context)) {
        g_object_unref(context);
        g_object_unref(settings);
        g_object_unref(foreign);
        return NULL;
    }
    Guest *g = g_new0(Guest, 1);
    g->parent = foreign;
    g->context = context;
    g->artifact = html != NULL;
    g->html = g_strdup(html);
    g->widget = g_object_ref_sink(gtk_window_new(GTK_WINDOW_POPUP));
    g->view = g_object_new(WEBKIT_TYPE_WEB_VIEW, "web-context", context, "settings", settings, NULL);
    g_object_unref(settings);
    gtk_container_add(GTK_CONTAINER(g->widget), GTK_WIDGET(g->view));
    gtk_widget_show(GTK_WIDGET(g->view));
    gtk_widget_realize(g->widget);
    gdk_window_reparent(gtk_widget_get_window(g->widget), foreign, 0, 0);
    g_signal_connect(g->view, "decide-policy", G_CALLBACK(decide), g);
    g_signal_connect(g->view, "create", G_CALLBACK(create), g);
    g_signal_connect(g->view, "permission-request", G_CALLBACK(permission), g);
    g_signal_connect(g->view, "run-file-chooser", G_CALLBACK(file_chooser), g);
    g_signal_connect(g->view, "script-dialog", G_CALLBACK(script_dialog), g);
    g_signal_connect(g->view, "authenticate", G_CALLBACK(authenticate), g);
    g_signal_connect(g->view, "print", G_CALLBACK(print_request), g);
    g_signal_connect(g->view, "show-notification", G_CALLBACK(notification), g);
    g_signal_connect(g->view, "load-changed", G_CALLBACK(load_changed), g);
    g_signal_connect(g->view, "load-failed", G_CALLBACK(load_failed), g);
    g_signal_connect(g->view, "web-process-terminated", G_CALLBACK(terminated), g);
    g_signal_connect(g->view, "button-press-event", G_CALLBACK(button), g);
    g_signal_connect(g->view, "key-press-event", G_CALLBACK(key), g);
    g_signal_connect(g->view, "context-menu", G_CALLBACK(menu), g);
    // Shared browser context: cancel each download once, at context scope.
    if (!g_object_get_data(G_OBJECT(context), "medousa-download-policy")) {
        g_signal_connect(context, "download-started", G_CALLBACK(download), NULL);
        g_object_set_data(G_OBJECT(context), "medousa-download-policy", GINT_TO_POINTER(1));
    }
    WebKitFindController *finder = webkit_web_view_get_find_controller(g->view);
    g_signal_connect(finder, "found-text", G_CALLBACK(found), g);
    g_signal_connect(finder, "failed-to-find-text", G_CALLBACK(not_found), g);
    if (html) {
        gtk_drag_dest_unset(GTK_WIDGET(g->view));
        g_signal_connect(g->view, "drag-drop", G_CALLBACK(suppress_drop), g);
        g->scheme = g_new0(struct SchemeSlot, 1);
        g->scheme->guest = g;
        webkit_web_context_register_uri_scheme(context, "medousa-preview", serve, g->scheme, g_free);
        g->phase = PREFLIGHT_PENDING;
        g->deadline = g_get_monotonic_time() + 15 * G_TIME_SPAN_SECOND;
        g->allowed_navigation = TRUE;
        webkit_web_view_load_uri(g->view, PREFLIGHT);
    }
    return g;
}

void md_guest_drop(Guest *g) {
    focus_parent(g);
    if (g->scheme) g->scheme->guest = NULL;
    g_signal_handlers_disconnect_by_data(webkit_web_view_get_find_controller(g->view), g);
    g_signal_handlers_disconnect_by_data(g->view, g);
    webkit_web_view_stop_loading(g->view);
    gtk_widget_destroy(g->widget);
    g_object_unref(g->widget);
    g_object_unref(g->context);
    g_object_unref(g->parent);
    g_free(g->html);
    g_free(g->opened);
    g_free(g->find);
    g_free(g);
}
void md_guest_pump(void) {
    for (unsigned i = 0; i < 32 && g_main_context_iteration(NULL, FALSE); ++i) {}
}
void md_guest_show(Guest *g, int x, int y, int w, int h) {
    if (w <= 0 || h <= 0) {
        if (g->visible) {
            focus_parent(g);
            gtk_widget_hide(g->widget);
        }
        g->visible = FALSE;
        g_clear_pointer(&g->opened, g_free);
        return;
    }
    if (!g->visible) gtk_widget_show(g->widget);
    if (!g->visible || x != g->x || y != g->y || w != g->w || h != g->h) {
        gtk_window_resize(GTK_WINDOW(g->widget), w, h);
        gdk_window_move_resize(gtk_widget_get_window(g->widget), x, y, w, h);
        g->x = x; g->y = y; g->w = w; g->h = h;
    }
    g->visible = TRUE;
}
int md_guest_scale(Guest *g) { return gdk_window_get_scale_factor(g->parent); }
int md_guest_phase(Guest *g) {
    if (g->phase == PREFLIGHT_PENDING && g->load == FINISHED && g->sent_preflight
        && !g_strcmp0(webkit_web_view_get_title(g->view), VERIFIED)) {
        g->phase = DOCUMENT_PENDING;
        g->allowed_navigation = TRUE;
        g->load = LOADING;
        webkit_web_view_load_uri(g->view, DOCUMENT);
    } else if (g->phase == DOCUMENT_PENDING && g->load == FINISHED && g->sent_document) {
        g->phase = READY;
        g_clear_pointer(&g->html, g_free);
    } else if ((g->phase == PREFLIGHT_PENDING || g->phase == DOCUMENT_PENDING)
               && g_get_monotonic_time() > g->deadline) {
        g->phase = FAILED;
        webkit_web_view_stop_loading(g->view);
    }
    return g->phase;
}
int md_guest_escape(Guest *g) { int e = g->escape; g->escape = FALSE; return e; }
int md_guest_focus(Guest *g) { int e = g->focus_event; g->focus_event = FALSE; return e; }
int md_guest_load(Guest *g) { return g->load; }
const char *md_guest_uri(Guest *g) { return webkit_web_view_get_uri(g->view); }
const char *md_guest_title(Guest *g) { return webkit_web_view_get_title(g->view); }
int md_guest_back(Guest *g) { return webkit_web_view_can_go_back(g->view); }
int md_guest_forward(Guest *g) { return webkit_web_view_can_go_forward(g->view); }
char *md_guest_opened(Guest *g) { return g_steal_pointer(&g->opened); }
void md_guest_free(char *s) { g_free(s); }
void md_guest_navigate(Guest *g, const char *uri) { if (!g->artifact && web_uri(uri)) webkit_web_view_load_uri(g->view, uri); }
void md_guest_action(Guest *g, int action) {
    if (g->artifact) return;
    switch (action) {
    case 1: webkit_web_view_go_back(g->view); break;
    case 2: webkit_web_view_go_forward(g->view); break;
    case 3: webkit_web_view_reload(g->view); break;
    case 4: webkit_web_view_stop_loading(g->view); g->load = STOPPED; break;
    }
}
void md_guest_zoom(Guest *g, double zoom) { if (!g->artifact) webkit_web_view_set_zoom_level(g->view, zoom); }
void md_guest_find(Guest *g, const char *text, int back) {
    if (g->artifact) return;
    g->found = 0;
    WebKitFindController *f = webkit_web_view_get_find_controller(g->view);
    if (!*text) webkit_find_controller_search_finish(f);
    else if (!g_strcmp0(g->find, text)) {
        if (back) webkit_find_controller_search_previous(f);
        else webkit_find_controller_search_next(f);
    } else webkit_find_controller_search(f, text, WEBKIT_FIND_OPTIONS_CASE_INSENSITIVE |
               WEBKIT_FIND_OPTIONS_WRAP_AROUND | (back ? WEBKIT_FIND_OPTIONS_BACKWARDS : 0), 10000);
    g_free(g->find);
    g->find = g_strdup(text);
}
int md_guest_found(Guest *g) { int n = g->found; g->found = 0; return n; }
const char *md_guest_sought(Guest *g) { return g->find; }
