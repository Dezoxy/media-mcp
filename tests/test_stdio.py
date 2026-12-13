"""Exercise the actual MCP process against a synthetic Flodni control API."""
import json
import os
from pathlib import Path
import queue
import subprocess
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

TOKEN = "fixture-test-token"
PRIVATE = "/private/fixture.mkv"
ROUTES = {
    "/api/health": {"status": "ok", "checks": {name: {"ok": True} for name in ("mount", "engine", "state_db")}, "warnings": []},
    "/api/startup": {
        "version": "fixture",
        "fuse": {"mounted": True, "mount_path": PRIVATE},
        "invalid_stubs": 0,
        "alarms": [],
    },
    "/api/sessions?limit=25": {
        "open": [{"path": PRIVATE, "confirmed": True, "failed_reads": 0}],
        "closed": [{"failed_reads": 2, "outcome": "dead_swarm"}],
    },
    "/api/library/audit": {
        "checked": 1,
        "mismatched_total": 0,
        "truncated": False,
        "mismatched": [],
        "unreadable": 0,
        "no_file_list": {"stubs": 0, "torrents": 0, "hashes": []},
        "orphan_records": [],
    },
    "/api/torrents/health": {
        "total": 1,
        "torrents": [{"hash": "fixture-secret-hash", "consecutive_failures": 1}],
    },
}
MEDIA_TOOLS = {
    "media_status",
    "media_versions",
    "media_connectivity",
    "media_diagnostics",
    "media_integrations",
    "media_capabilities",
}
FLODNI_TOOLS = {
    "flodni_status",
    "flodni_sessions",
    "flodni_library_audit",
    "flodni_torrent_health",
}
TOOLS = MEDIA_TOOLS | FLODNI_TOOLS


@unittest.skipUnless(os.environ.get("MEDIA_MCP_BIN"), "set MEDIA_MCP_BIN to enable")
class MediaMcpStdio(unittest.TestCase):
    def setUp(self):
        requests = self.requests = []
        failures = self.failures = set()

        class Upstream(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                requests.append((self.command, self.path, self.headers.get("Authorization")))
                if self.path not in ROUTES:
                    self.send_error(404)
                    return
                failed = self.path in failures
                body = json.dumps(
                    {"error": f"{PRIVATE} {TOKEN}"} if failed else ROUTES[self.path]
                ).encode()
                self.send_response(500 if failed else 200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        upstream = ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
        server = threading.Thread(target=upstream.serve_forever, daemon=True)
        server.start()
        self.addCleanup(upstream.server_close)
        self.addCleanup(server.join, 5)
        self.addCleanup(upstream.shutdown)

        binary = Path(os.environ["MEDIA_MCP_BIN"]).resolve()
        process = self.process = subprocess.Popen(
            [binary],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            env={
                **os.environ,
                "FLODNI_URL": f"http://127.0.0.1:{upstream.server_port}",
                "FLODNI_TOKEN": TOKEN,
            },
        )

        def cleanup_process():
            if process.poll() is None:
                process.kill()
            process.wait(timeout=5)
            process.stdin.close()
            process.stdout.close()

        self.addCleanup(cleanup_process)
        responses = self.responses = queue.Queue()

        def read_responses():
            try:
                for line in process.stdout:
                    responses.put(line)
            finally:
                responses.put(None)

        threading.Thread(target=read_responses, daemon=True).start()
        self.request_id = 0
        result = self.request(
            "initialize",
            {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "stdio-smoke", "version": "0.1.0"},
            },
        )
        self.assertEqual(result["protocolVersion"], "2025-11-25")
        self.send({"method": "notifications/initialized"})

    def send(self, message):
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
        self.process.stdin.flush()

    def request(self, method, params):
        self.request_id += 1
        self.send({"id": self.request_id, "method": method, "params": params})
        try:
            line = self.responses.get(timeout=15)
        except queue.Empty:
            self.fail(f"MCP request {method} timed out")
        self.assertIsNotNone(line, f"MCP closed stdout during {method}")
        response = json.loads(line)
        self.assertEqual(response.get("id"), self.request_id)
        return response["result"]

    def call(self, tool):
        return self.request("tools/call", {"name": tool, "arguments": {}})

    def test_read_only_tools(self):
        definitions = self.request("tools/list", {})["tools"]
        self.assertEqual({tool["name"] for tool in definitions}, TOOLS)
        for tool in definitions:
            self.assertTrue(tool["annotations"]["readOnlyHint"])
            if tool["name"] not in FLODNI_TOOLS:
                continue
            result = self.call(tool["name"])
            self.assertFalse(result.get("isError"), result)
            expected_key, expected_value = {
                "flodni_status": ("healthy", True),
                "flodni_sessions": ("closed_with_failed_reads", 1),
                "flodni_library_audit": ("checked", 1),
                "flodni_torrent_health": ("report_rows_with_failures", 1),
            }[tool["name"]]
            self.assertEqual(result["structuredContent"][expected_key], expected_value)
            wire = json.dumps(result)
            for private in (PRIVATE, TOKEN, "fixture-secret-hash"):
                self.assertNotIn(private, wire)

        self.assertEqual({path for _, path, _ in self.requests}, ROUTES.keys())
        for method, path, authorization in self.requests:
            self.assertEqual(method, "GET")
            if path != "/api/health":
                self.assertEqual(authorization, f"Bearer {TOKEN}")

    def test_upstream_error_is_redacted(self):
        self.failures.add("/api/library/audit")
        result = self.call("flodni_library_audit")
        self.assertTrue(result["isError"])
        wire = json.dumps(result)
        self.assertNotIn(PRIVATE, wire)
        self.assertNotIn(TOKEN, wire)

    def test_partial_status_preserves_health(self):
        self.failures.add("/api/startup")
        status = self.call("flodni_status")["structuredContent"]
        self.assertTrue(status["healthy"])
        self.assertIsNone(status["startup_ready"])
        self.assertIsNone(status["invalid_stubs"])
        self.assertTrue(status["startup_error"])
        self.assertNotIn(TOKEN, json.dumps(status))
