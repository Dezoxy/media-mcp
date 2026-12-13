"""Exercise the multi-integration server against synthetic local APIs."""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import queue
import subprocess
import tempfile
import threading
import unittest

import test_stdio

SONARR_KEY = "fixture-sonarr-key"
GRAFANA_TOKEN = "fixture-grafana-token"
PRIVATE = "private-fixture-metadata"
TOOLS = test_stdio.MEDIA_TOOLS


@unittest.skipUnless(os.environ.get("MEDIA_MCP_BIN"), "set MEDIA_MCP_BIN to enable")
class MediaIntegrations(unittest.TestCase):
    send = test_stdio.MediaMcpStdio.send
    request = test_stdio.MediaMcpStdio.request
    call = test_stdio.MediaMcpStdio.call

    def upstream(self, routes, *, header=None, credential=None):
        requests = []
        denied = set()

        class Upstream(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                supplied = self.headers.get(header) if header else None
                requests.append((
                    self.command, self.path,
                    self.headers.get("X-Api-Key"),
                    self.headers.get("Authorization"),
                ))
                if self.path not in routes:
                    status = 404
                    payload = {"error": PRIVATE}
                elif self.path in denied or supplied != credential:
                    status = 401
                    payload = {"error": f"{PRIVATE} {credential}"}
                else:
                    status = 200
                    route = routes[self.path]
                    payload = {**route, "private": PRIVATE} if isinstance(route, dict) else route
                body = (payload if isinstance(payload, str) else json.dumps(payload)).encode()
                self.send_response(status)
                self.send_header("Content-Type", "text/plain" if isinstance(payload, str) else "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        upstream = ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
        thread = threading.Thread(target=upstream.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(upstream.server_close)
        self.addCleanup(thread.join, 5)
        self.addCleanup(upstream.shutdown)
        return f"http://127.0.0.1:{upstream.server_port}", requests, denied

    def setUp(self):
        self.home = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.sonarr_key_file = self.home / "sonarr-key"
        self.sonarr_key_file.write_text(SONARR_KEY + "\n")
        self.sonarr_key_file.chmod(0o600)
        self.sonarr_url, self.sonarr_calls, self.sonarr_denied = self.upstream(
            {"/api/v3/system/status": {"appName": "Sonarr", "version": "4.0.0"}},
            header="X-Api-Key",
            credential=SONARR_KEY,
        )
        self.grafana_url, self.grafana_calls, self.grafana_denied = self.upstream(
            {
                "/api/org": {"id": 1, "name": PRIVATE},
                "/api/health": {"database": "ok", "version": "11.0.0"},
                "/api/datasources": [{"name": PRIVATE}],
                "/api/search?type=dash-db&limit=100": [{"title": PRIVATE}],
                "/api/prometheus/grafana/api/v1/rules": {"data": {"groups": []}},
            },
            header="Authorization",
            credential=f"Bearer {GRAFANA_TOKEN}",
        )

    def start(self, environment):
        binary = Path(os.environ["MEDIA_MCP_BIN"]).resolve()
        process = self.process = subprocess.Popen(
            [binary],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, text=True,
            env={"HOME": str(self.home), **environment},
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
                "clientInfo": {"name": "integration-smoke", "version": "0.1.0"},
            },
        )
        self.assertEqual(result["protocolVersion"], "2025-11-25")
        self.send({"method": "notifications/initialized"})

    def start_with_environment(self):
        self.start({
            "SONARR_URL": self.sonarr_url,
            "SONARR_TOKEN_FILE": str(self.sonarr_key_file),
            "GRAFANA_URL": self.grafana_url,
            "GRAFANA_TOKEN": GRAFANA_TOKEN,
        })

    def connectivity(self):
        result = self.call("media_connectivity")
        self.assertFalse(result.get("isError"), result)
        wire = json.dumps(result)
        for private in (
            PRIVATE, SONARR_KEY, GRAFANA_TOKEN, self.sonarr_url,
            self.grafana_url, str(self.sonarr_key_file),
        ):
            self.assertNotIn(private, wire)
        return {row["name"].lower(): row for row in result["structuredContent"]["services"]}

    def assert_service(self, row, *, status="ok", version, authenticated=True):
        self.assertEqual(row["status"], status)
        self.assertIs(row["authenticated"], authenticated)
        self.assertIs(row["reachable"], True)
        self.assertEqual(row.get("version"), version)

    def test_environment_credentials_are_isolated(self):
        self.start_with_environment()
        definitions = self.request("tools/list", {})["tools"]
        self.assertEqual({tool["name"] for tool in definitions}, TOOLS)
        for tool in definitions:
            self.assertTrue(tool["annotations"]["readOnlyHint"])
        rows = self.connectivity()
        self.assertEqual(set(rows), {"sonarr", "grafana"})
        self.assert_service(rows["sonarr"], version="4.0.0")
        self.assert_service(rows["grafana"], version="11.0.0")
        self.assertEqual(
            self.sonarr_calls, [("GET", "/api/v3/system/status", SONARR_KEY, None)],
        )
        self.assertEqual(
            self.grafana_calls,
            [
                ("GET", "/api/org", None, f"Bearer {GRAFANA_TOKEN}"),
                ("GET", "/api/health", None, f"Bearer {GRAFANA_TOKEN}"),
            ],
        )

    def test_unauthorized_service_does_not_hide_healthy_service(self):
        self.sonarr_denied.add("/api/v3/system/status")
        self.start_with_environment()
        rows = self.connectivity()
        self.assert_service(
            rows["sonarr"], status="unauthorized", version=None, authenticated=False,
        )
        self.assert_service(rows["grafana"], version="11.0.0")

    def test_toml_with_token_file(self):
        config = self.home / "media-mcp.toml"
        config.write_text(
            "[integrations.sonarr]\n"
            "enabled = true\n"
            f"url = {json.dumps(self.sonarr_url)}\n"
            f"api_key_file = {json.dumps(str(self.sonarr_key_file))}\n"
        )
        self.start({"MEDIA_MCP_CONFIG": str(config)})
        rows = self.connectivity()
        self.assertEqual(set(rows), {"sonarr"})
        self.assert_service(rows["sonarr"], version="4.0.0")
        self.assertFalse(self.grafana_calls)

    def test_flodni_environment_compatibility(self):
        base, _, _ = self.upstream(
            test_stdio.ROUTES, header="Authorization", credential=f"Bearer {test_stdio.TOKEN}",
        )
        self.start({"FLODNI_URL": base, "FLODNI_TOKEN": test_stdio.TOKEN})
        definitions = self.request("tools/list", {})["tools"]
        self.assertTrue(test_stdio.TOOLS <= {tool["name"] for tool in definitions})
        report = self.call("flodni_sessions")["structuredContent"]
        self.assertEqual(report["open"], 1)
        self.assertNotIn(test_stdio.TOKEN, json.dumps(report))


    def test_grafana_partial_access_preserves_primary_authentication(self):
        self.grafana_denied.add("/api/datasources")
        self.start_with_environment()
        rows = {r["name"]: r for r in self.overview("media_diagnostics")["services"]}
        self.assertEqual(rows["grafana"]["status"], "partial")
        self.assertIs(rows["grafana"]["authenticated"], True)
        self.assertEqual(rows["grafana"]["details"]["datasources"], "unauthorized")
        self.assertEqual(rows["sonarr"]["status"], "ok")

    def test_bad_upstream_response_is_redacted(self):
        base, _, _ = self.upstream(
            {"/api/v3/system/status": PRIVATE},
            header="X-Api-Key", credential=SONARR_KEY,
        )
        self.start({"SONARR_URL": base, "SONARR_TOKEN_FILE": str(self.sonarr_key_file)})
        row = self.connectivity()["sonarr"]
        self.assertNotEqual(row["status"], "ok")

    def test_cloud_bridge_reports_health_without_authentication(self):
        base, calls, _ = self.upstream({"/health": "ok"})
        self.start({"CLOUD_BRIDGE_URL": base})
        row, = self.connectivity().values()
        self.assert_service(row, version=None, authenticated=None)
        self.assertEqual(calls, [("GET", "/health", None, None)])

    def test_media_overview_tools_return_structured_reports(self):
        self.start_with_environment()
        for tool in ("media_integrations", "media_capabilities"):
            with self.subTest(tool=tool):
                report = self.overview(tool)
                rows = {row["name"].lower(): row for row in report["services"]}
                for service in ("sonarr", "grafana"):
                    self.assertTrue(rows[service]["enabled"])
                self.assertFalse(self.sonarr_calls)
                self.assertFalse(self.grafana_calls)

        for tool in ("media_status", "media_versions", "media_diagnostics"):
            with self.subTest(tool=tool):
                rows = {row["name"].lower(): row for row in self.overview(tool)["services"]}
                for service, version in (("sonarr", "4.0.0"), ("grafana", "11.0.0")):
                    self.assertEqual(rows[service]["status"], "ok")
                    if tool == "media_versions":
                        self.assertEqual(rows[service]["version"], version)

    def overview(self, tool):
        result = self.call(tool)
        self.assertFalse(result.get("isError"), result)
        wire = json.dumps(result)
        for private in (PRIVATE, SONARR_KEY, GRAFANA_TOKEN):
            self.assertNotIn(private, wire)
        return result["structuredContent"]
