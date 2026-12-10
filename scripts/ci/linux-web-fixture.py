#!/usr/bin/env python3
"""Loopback-only test doubles; no daemon, keyring, real credential or user data."""
import hashlib
import json
import pathlib
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

base = pathlib.Path(sys.argv[1])
# An intentionally public marker satisfies the production client's local record
# shape. It is not provisioned by a daemon and has no authority. Never use real
# credentials or copy an existing Medousa directory to run this test.
marker = "public-medousa-linux-ui-fixture"
date = "2026-01-02T00:00:00Z"
artifact_id = "linux-smoke-artifact"
session_id = "linux-smoke-session"

BROWSER = """<!doctype html><meta charset=utf-8><title>Linux Browser Fixture</title>
<body style="background:#1355a1;color:white;font:28px sans-serif;padding:35px">
<h1>Linux Browser Fixture</h1><a style="color:white" href="/next">Next synthetic page</a>
<p><input placeholder="Synthetic text field"></p>
<p><a style="color:white" href="/popup" target="_blank">Open synthetic tab</a></p>
<p id="popup-state">Waiting for timer</p>
<script>
setTimeout(() => {
    window.open('/blocked-browser-popup', '_blank');
    document.getElementById('popup-state').textContent = 'Popup timer ran';
}, 200);
</script>"""
NEXT = """<!doctype html><title>Linux Browser Next</title><body style="background:#925415;color:white;font:28px sans-serif;padding:35px"><h1>Linux Browser Next</h1>"""

POPUP = "<!doctype html><title>Linux Browser Popup</title><h1>Linux Browser Popup</h1>"


def artifact(origin):
    return f"""<!doctype html><meta charset=utf-8><title>Linux Artifact Fixture</title>
<link rel="preconnect" href="{origin}"><link rel="prefetch" href="{origin}/blocked-prefetch">
<img src="{origin}/blocked-image" hidden><iframe src="{origin}/blocked-frame" hidden></iframe>
<body style="background:#643085;color:white;font:24px sans-serif;padding:32px;min-height:1100px">
<h1>Linux Artifact Fixture</h1><p id="check">Waiting for inline script</p>
<button style="font:20px sans-serif;padding:12px" id="guest-control">Click isolated guest</button>
<a id="blocked-link" style="color:white;padding-left:16px" href="{origin}/blocked-navigation">Blocked navigation</a>
<p id="guest-state">Waiting for guest button</p>
<p id="navigation-state">Waiting for blocked link</p>
<script>
let storage = false; try {{ void localStorage; }} catch(e) {{ storage = e.name === 'SecurityError'; }}
if (self.origin === 'null' && storage && !navigator.clipboard && !self.RTCPeerConnection)
    document.getElementById('check').textContent = 'Opaque guest; inline script verified';
else document.getElementById('check').textContent = 'Isolation check failed';
document.getElementById('guest-control').addEventListener('click', () => {{
    document.getElementById('guest-state').textContent = 'Guest button exercised';
}});
document.getElementById('blocked-link').addEventListener('click', () => {{
    document.getElementById('navigation-state').textContent = 'Blocked link exercised';
    // The guest policy, not the fixture, must deny the default navigation.
}});
fetch('{origin}/blocked-fetch').catch(()=>{{}});
</script>"""


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def respond(self, data, content_type="application/json", status=200):
        if not isinstance(data, str):
            data = json.dumps(data)
        body = data.encode()
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def record(self):
        # Do not write header values or request bodies to the evidence log.
        print(f"{self.command} {self.path}", flush=True)

    def do_GET(self):
        self.record()
        if self.path in ("/browser", "/next", "/popup", "/favicon.ico"):
            if self.headers.get("Authorization"):
                raise AssertionError("workshop auth reached ordinary browser")
            self.respond({"/next": NEXT, "/popup": POPUP}.get(self.path, BROWSER), "text/html")
        elif self.path == "/v1/health":
            assert self.headers.get("Authorization") == f"Bearer {marker}"
            self.respond({"runtime": {"authority_id": "auth_" + "a" * 64,
                          "product_version": "fixture", "build_revision": "fixture",
                          "contract_revision": 1, "base_schema_revision": 1,
                          "deployment_profile": "personal", "deployment_target": "desktop",
                          "advertised_capabilities": []}, "status": "ok", "backend": "fixture",
                          "worker_id": "fixture", "now_utc": date, "tool_registry_count": 0})
        else:
            self.respond({}, status=404)

    def do_POST(self):
        self.record()
        if self.path not in ("/v1/runtime/artifact/list-ui", "/v1/runtime/artifact/fetch"):
            self.respond({}, status=404)
            return
        assert self.headers.get("Authorization") == f"Bearer {marker}"
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        body = artifact(origin)
        if self.path.endswith("/list-ui"):
            self.respond({"artifacts": [{"artifact_id": artifact_id, "session_id": session_id,
                          "label": "Synthetic Linux artifact", "presentation": "inline",
                          "byte_size": len(body.encode()), "stored_at_utc": date}]})
        else:
            assert req == {"artifact_id": artifact_id, "session_id": session_id}, req
            self.respond({"artifact_id": artifact_id, "mime": "text/html", "label": "Fixture",
                          "body": body, "byte_size": len(body.encode())})


with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
    origin = f"http://127.0.0.1:{server.server_port}"
    data = base / "data"
    records = data / "credentials"
    records.mkdir(mode=0o700)
    record_id = "synthetic-profile-record"
    (records / "home-local.json").write_text(json.dumps({
        "version": 1, "name": "home-local", "credentialId": record_id,
        "tokenSha256": hashlib.sha256(marker.encode()).hexdigest(),
        "secretStore": {"kind": "owner_only_file", "relative_path": "credentials/home-local.secret"},
    }))
    (records / "home-local.secret").write_text(json.dumps({"credentialId": record_id, "token": marker}))
    (data / "workshops.json").write_text(json.dumps({"version": 1, "activeWorkshopId": "personal",
        "workshops": [{"id": "personal", "label": "Synthetic workshop", "kind": "local",
                       "url": origin, "dataDir": str(data), "bind": f"127.0.0.1:{server.server_port}",
                       "createdAt": date, "updatedAt": date}]}))
    (base / "url").write_text(origin)
    server.serve_forever()
