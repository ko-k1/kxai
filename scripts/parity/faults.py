"""Faults the parity runner injects between a harness and the model server (I-092).

`StreamCutProxy` passes every request through to the model server and cuts
one streamed response mid-answer: after `after_bytes` of its body, the
connection closes without the chunked body's end, as a network cut leaves
it, so the harness's HTTP client sees an incomplete response rather than a
short complete one. It cuts once per run; every later response passes whole.

Standard library only. The log names each request's method, path, status,
size, and whether it was cut; never a header, so a key a harness sends
never reaches it.
"""

from __future__ import annotations

import http.client
import http.server
import json
import socket
import sys
import threading
import time
import urllib.parse
from pathlib import Path

# Hop-by-hop headers, which a proxy never forwards (RFC 9110 section 7.6.1).
HOP_BY_HOP = frozenset(
    {"connection", "keep-alive", "proxy-authenticate", "proxy-authorization", "te", "trailer", "transfer-encoding", "upgrade"}
)
UPSTREAM_TIMEOUT_S = 3600


class QuietServer(http.server.ThreadingHTTPServer):
    """A threading server that drops a peer's reset without a traceback:
    a cut connection is this proxy's purpose, and a harness may drop one."""

    daemon_threads = True

    def handle_error(self, request, client_address) -> None:
        if isinstance(sys.exc_info()[1], (ConnectionError, TimeoutError)):
            return
        super().handle_error(request, client_address)


class StreamCutProxy:
    """A local HTTP proxy in front of `upstream_base_url` that cuts one stream."""

    def __init__(self, upstream_base_url: str, after_bytes: int, log_path: Path) -> None:
        parts = urllib.parse.urlsplit(upstream_base_url)
        self.upstream_scheme = parts.scheme
        self.upstream_host = parts.hostname or "127.0.0.1"
        self.upstream_port = parts.port or (443 if parts.scheme == "https" else 80)
        self.upstream_path = parts.path.rstrip("/")
        self.after_bytes = after_bytes
        self.log_path = log_path
        self.cuts = 0
        self._lock = threading.Lock()
        proxy = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, format: str, *args: object) -> None:  # noqa: A002 - the base class's name
                pass  # WHY: the proxy keeps its own log, with no headers

            def do_GET(self) -> None:
                proxy._forward(self)

            def do_POST(self) -> None:
                proxy._forward(self)

        self.server = QuietServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    @property
    def base_url(self) -> str:
        """The URL a harness is given in place of the model server's: the same path, on the proxy."""
        return f"http://127.0.0.1:{self.server.server_address[1]}{self.upstream_path}"

    def start(self) -> "StreamCutProxy":
        self.thread.start()
        return self

    def stop(self) -> None:
        self.server.shutdown()
        self.server.server_close()

    def _log(self, **event: object) -> None:
        event["at"] = round(time.time(), 3)
        with self._lock, self.log_path.open("a", encoding="utf-8") as log:
            log.write(json.dumps(event) + "\n")

    def _take_cut(self) -> bool:
        """Whether this response is the one to cut: the first stream to reach the limit."""
        with self._lock:
            if self.cuts:
                return False
            self.cuts += 1
            return True

    def _connection(self) -> http.client.HTTPConnection:
        if self.upstream_scheme == "https":
            return http.client.HTTPSConnection(self.upstream_host, self.upstream_port, timeout=UPSTREAM_TIMEOUT_S)
        return http.client.HTTPConnection(self.upstream_host, self.upstream_port, timeout=UPSTREAM_TIMEOUT_S)

    def _forward(self, handler: http.server.BaseHTTPRequestHandler) -> None:
        length = int(handler.headers.get("Content-Length") or 0)
        body = handler.rfile.read(length) if length else None
        headers = {
            name: value
            for name, value in handler.headers.items()
            if name.lower() not in HOP_BY_HOP and name.lower() != "host"
        }
        headers["Host"] = self.upstream_host if self.upstream_port in (80, 443) else f"{self.upstream_host}:{self.upstream_port}"
        upstream = self._connection()
        try:
            upstream.request(handler.command, handler.path, body=body, headers=headers)
            response = upstream.getresponse()
        except OSError as error:
            self._log(method=handler.command, path=handler.path, status=502, bytes=0, cut=False, error=str(error))
            handler.send_error(502, "the model server did not answer the proxy")
            return
        try:
            if "text/event-stream" in (response.getheader("Content-Type") or ""):
                self._stream(handler, response)
            else:
                data = response.read()
                handler.send_response(response.status, response.reason)
                for name, value in response.getheaders():
                    if name.lower() not in HOP_BY_HOP and name.lower() != "content-length":
                        handler.send_header(name, value)
                handler.send_header("Content-Length", str(len(data)))
                handler.end_headers()
                handler.wfile.write(data)
                self._log(method=handler.command, path=handler.path, status=response.status, bytes=len(data), cut=False)
        finally:
            upstream.close()

    def _stream(self, handler: http.server.BaseHTTPRequestHandler, response: http.client.HTTPResponse) -> None:
        handler.send_response(response.status, response.reason)
        for name, value in response.getheaders():
            if name.lower() not in HOP_BY_HOP and name.lower() != "content-length":
                handler.send_header(name, value)
        handler.send_header("Transfer-Encoding", "chunked")
        handler.end_headers()
        sent = 0
        while True:
            chunk = response.read1(8192)
            if not chunk:
                break
            if sent + len(chunk) >= self.after_bytes and self._take_cut_once_per_response(sent):
                head = chunk[: max(self.after_bytes - sent, 1)]
                handler.wfile.write(f"{len(head):x}\r\n".encode() + head + b"\r\n")
                handler.wfile.flush()
                sent += len(head)
                self._log(method=handler.command, path=handler.path, status=response.status, bytes=sent, cut=True)
                # WHY no closing chunk: the client must see the body cut, not ended.
                handler.close_connection = True
                try:
                    handler.connection.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
                return
            handler.wfile.write(f"{len(chunk):x}\r\n".encode() + chunk + b"\r\n")
            handler.wfile.flush()
            sent += len(chunk)
        handler.wfile.write(b"0\r\n\r\n")
        handler.wfile.flush()
        self._log(method=handler.command, path=handler.path, status=response.status, bytes=sent, cut=False)

    def _take_cut_once_per_response(self, sent: int) -> bool:
        # WHY `sent < after_bytes`: a response that already passed the limit
        # whole (the run's cut was taken elsewhere) is not cut later.
        return sent < self.after_bytes and self._take_cut()
