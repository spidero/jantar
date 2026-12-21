#!/usr/bin/env python3
"""A small WebDAV server for the scenarios: one folder, read-only, Basic login.

    webdav-server.py ROOT PORT USER PASSWORD

Answers OPTIONS, PROPFIND (depth 0 and 1), GET and HEAD; enough for gvfs to mount it
and list and read its files. Only on 127.0.0.1; for tests, never for real files.
"""

import base64
import email.utils
import html
import os
import sys
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ROOT, PORT, USER, PASSWORD = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4]
TOKEN = "Basic " + base64.b64encode(f"{USER}:{PASSWORD}".encode()).decode()


def prop(href, path):
    st = os.stat(path)
    is_dir = os.path.isdir(path)
    kind = "<D:resourcetype><D:collection/></D:resourcetype>" if is_dir else "<D:resourcetype/>"
    size = "" if is_dir else f"<D:getcontentlength>{st.st_size}</D:getcontentlength>"
    date = email.utils.formatdate(st.st_mtime, usegmt=True)
    return (
        f"<D:response><D:href>{html.escape(href)}</D:href><D:propstat><D:prop>"
        f"<D:displayname>{html.escape(os.path.basename(path.rstrip('/')))}</D:displayname>"
        f"{kind}{size}<D:getlastmodified>{date}</D:getlastmodified>"
        "</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
    )


class Dav(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        sys.stderr.write("webdav: " + fmt % args + "\n")

    def local(self):
        rel = urllib.parse.unquote(urllib.parse.urlsplit(self.path).path)
        full = os.path.realpath(os.path.join(ROOT, rel.lstrip("/")))
        root = os.path.realpath(ROOT)
        return full if full == root or full.startswith(root + os.sep) else None

    def authorized(self):
        if self.headers.get("Authorization") == TOKEN:
            return True
        body = b"login needed"
        self.send_response(401)
        self.send_header("WWW-Authenticate", 'Basic realm="jantar test"')
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
        return False

    def skip_body(self):
        n = int(self.headers.get("Content-Length") or 0)
        if n:
            self.rfile.read(n)

    def reply(self, code, body=b"", kind="text/plain"):
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def do_OPTIONS(self):
        self.skip_body()
        self.send_response(200)
        self.send_header("DAV", "1")
        self.send_header("Allow", "OPTIONS, PROPFIND, GET, HEAD")
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_PROPFIND(self):
        self.skip_body()
        if not self.authorized():
            return
        path = self.local()
        if path is None or not os.path.exists(path):
            return self.reply(404)
        href = urllib.parse.urlsplit(self.path).path
        parts = [prop(href, path)]
        if os.path.isdir(path) and self.headers.get("Depth", "1") != "0":
            base = href if href.endswith("/") else href + "/"
            for name in sorted(os.listdir(path)):
                child = os.path.join(path, name)
                tail = "/" if os.path.isdir(child) else ""
                parts.append(prop(base + urllib.parse.quote(name) + tail, child))
        body = ('<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:">'
                + "".join(parts) + "</D:multistatus>").encode()
        self.reply(207, body, 'application/xml; charset="utf-8"')

    def do_GET(self):
        if not self.authorized():
            return
        path = self.local()
        if path is None or not os.path.isfile(path):
            return self.reply(404)
        with open(path, "rb") as f:
            self.reply(200, f.read(), "application/octet-stream")

    do_HEAD = do_GET


ThreadingHTTPServer(("127.0.0.1", PORT), Dav).serve_forever()
