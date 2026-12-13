"""Exercise the HTTP MCP endpoint against synthetic Flodni metadata."""

import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import subprocess
import threading
import time
import unittest

from test_stdio import PRIVATE, ROUTES, TOKEN, TOOLS

PORTAL_TOKEN = "test-portal-token"
PROTOCOL = "2025-11-25"


@unittest.skipUnless(os.environ.get("MEDIA_MCP_BIN"), "set MEDIA_MCP_BIN to enable")
class MediaMcpHttpStartup(unittest.TestCase):
    def assert_rejected(self, args, bind, error):
        binary = Path(os.environ["MEDIA_MCP_BIN"]).resolve()
        result = subprocess.run(
            [binary, *args],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=10,
            env={
                "FLODNI_URL": "http://127.0.0.1:9080",
                "FLODNI_TOKEN": TOKEN,
                "MEDIA_MCP_BIND": bind,
            },
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(error, result.stderr)
        self.assertNotIn(TOKEN, result.stderr)
        self.assertEqual(result.stdout, "")

    def test_fails_closed_without_authentication(self):
        self.assert_rejected(
            ["--http"], "127.0.0.1:8080", "HTTP authentication is not configured"
        )

    def test_rejects_external_bind(self):
        self.assert_rejected(["--http"], "0.0.0.0:8080", "expected loopback address")

    def test_rejects_unknown_argument(self):
        self.assert_rejected(["--unknown"], "127.0.0.1:8080", "usage:")


@unittest.skipUnless(
    os.environ.get("MEDIA_MCP_TEST_VERIFIER_BIN"),
    "set MEDIA_MCP_TEST_VERIFIER_BIN to a test build with a synthetic verifier",
)
class MediaMcpHttp(unittest.TestCase):
    def setUp(self):
        requests = self.requests = []

        class Upstream(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                requests.append((self.path, self.headers.get("Authorization")))
                if self.path not in ROUTES:
                    self.send_error(404)
                    return
                body = json.dumps(ROUTES[self.path]).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        upstream = ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
        thread = threading.Thread(target=upstream.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(upstream.server_close)
        self.addCleanup(thread.join, 5)
        self.addCleanup(upstream.shutdown)

        with socket.socket() as reservation:
            reservation.bind(("127.0.0.1", 0))
            self.port = reservation.getsockname()[1]
        self.host = f"127.0.0.1:{self.port}"
        self.auth = {"Authorization": f"Bearer {PORTAL_TOKEN}"}
        binary = Path(os.environ["MEDIA_MCP_TEST_VERIFIER_BIN"]).resolve()
        process = subprocess.Popen(
            [binary, "--http"],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
            env={
                **os.environ,
                "FLODNI_URL": f"http://127.0.0.1:{upstream.server_port}",
                "FLODNI_TOKEN": TOKEN,
                "MEDIA_MCP_BIND": self.host,
                "MEDIA_MCP_HTTP_TOKEN": PORTAL_TOKEN,
            },
        )

        def cleanup_process():
            if process.poll() is None:
                process.kill()
            process.wait(timeout=5)
            process.stderr.close()

        self.addCleanup(cleanup_process)
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if process.poll() is not None:
                self.fail(f"MCP exited at startup: {process.stderr.read()}")
            try:
                with socket.create_connection(("127.0.0.1", self.port), timeout=0.1):
                    break
            except OSError:
                time.sleep(0.05)
        else:
            self.fail("HTTP MCP server did not start")

    def send(self, message, *, headers=None, path="/mcp", authenticated=True):
        request_headers = {
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "MCP-Protocol-Version": PROTOCOL,
        }
        if authenticated:
            request_headers.update(self.auth)
        if headers:
            request_headers.update(headers)
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            connection.request(
                "POST",
                path,
                json.dumps({"jsonrpc": "2.0", **message}),
                request_headers,
            )
            response = connection.getresponse()
            self.assertIsNone(response.getheader("Location"))
            return response.status, response.read(), dict(response.getheaders())
        finally:
            connection.close()

    def initialize_message(self):
        return {
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL,
                "capabilities": {},
                "clientInfo": {"name": "http-smoke", "version": "0.1.0"},
            },
        }

    def test_stateless_tools(self):
        status, body, headers = self.send(self.initialize_message())
        self.assertEqual(status, 200, body)
        self.assertEqual(json.loads(body)["result"]["protocolVersion"], PROTOCOL)
        self.assertNotIn("mcp-session-id", {key.lower() for key in headers})
        status, _, _ = self.send({"method": "notifications/initialized"})
        self.assertEqual(status, 202)
        status, body, _ = self.send({"id": 2, "method": "tools/list", "params": {}})
        self.assertEqual(status, 200, body)
        definitions = json.loads(body)["result"]["tools"]
        self.assertEqual({tool["name"] for tool in definitions}, TOOLS)
        status, body, _ = self.send(
            {
                "id": 3,
                "method": "tools/call",
                "params": {"name": "flodni_sessions", "arguments": {}},
            }
        )
        self.assertEqual(status, 200, body)
        self.assertNotIn(PRIVATE.encode(), body)
        self.assertNotIn(TOKEN.encode(), body)
        self.assertNotIn(PORTAL_TOKEN.encode(), body)
        self.assertEqual(json.loads(body)["result"]["structuredContent"]["open"], 1)
        self.assertEqual(self.requests, [("/api/sessions?limit=25", f"Bearer {TOKEN}")])

    def test_rejects_missing_or_wrong_token(self):
        for headers in ({}, {"Authorization": "Bearer invalid"}):
            with self.subTest(headers=headers):
                status, _, reply = self.send(
                    self.initialize_message(), headers=headers, authenticated=False
                )
                self.assertEqual(status, 401)
                self.assertTrue(
                    {key.lower(): value for key, value in reply.items()}[
                        "www-authenticate"
                    ].lower().startswith("bearer")
                )
        self.assertFalse(self.requests)

    def test_rejects_untrusted_origin_and_host(self):
        for headers in ({"Origin": "https://untrusted.invalid"}, {"Host": "untrusted.invalid"}):
            with self.subTest(headers=headers):
                status, _, _ = self.send(self.initialize_message(), headers=headers)
                self.assertIn(status, (400, 403, 421))
        self.assertFalse(self.requests)

    def test_exact_endpoint(self):
        for path in ("/", "/mcp/", "/mcp/extra"):
            with self.subTest(path=path):
                status, _, _ = self.send(self.initialize_message(), path=path)
                self.assertEqual(status, 404)
        self.assertFalse(self.requests)
