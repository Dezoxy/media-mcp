"""Exercise provider and queue diagnostics over stdio with synthetic data."""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import threading

from test_integrations import MediaMcpProcess, PRIVATE, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG, TOOLS
from test_media_arr import (
    RADARR_QUEUE, RADARR_TOKEN, RADARR_TOOLS,
    SONARR_QUEUE, SONARR_TOKEN, SONARR_TOOLS,
    page,
)

PROWLARR_KEY = "fixture-prowlarr-key"
PROWLARR_TOOLS = {"prowlarr_status", "prowlarr_history"}
PROWLARR_STATUS = "/api/v1/indexerstatus"
PROWLARR_HEALTH = "/api/v1/health"
PROWLARR_HISTORY = "/api/v1/history?page={page}&pageSize=10&sortKey=date&sortDirection=descending"
PRIVATE_QUERY = "synthetic-private-indexer-query"
PRIVATE_RELEASE = "Synthetic.Private.Release.S01E02.1080p.mkv"
HISTORY_DATE = "2026-01-02T03:04:05Z"
LAST_SUCCESS = 1700000000


class MediaDownloads(MediaMcpProcess):
    def assert_private_data_absent(self, response):
        wire = json.dumps(response)
        for marker in (
            PRIVATE, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG, PRIVATE_QUERY, PRIVATE_RELEASE,
            PROWLARR_KEY, SONARR_TOKEN, RADARR_TOKEN, "127.0.0.1",
        ):
            self.assertNotIn(marker, wire)

    def report(self, tool, arguments=None):
        result = self.call(tool, arguments)
        self.assert_private_data_absent(result)
        self.assertFalse(result.get("isError"), result)
        return result["structuredContent"]

    def assert_expected_fields(self, actual, **expected):
        self.assertEqual({key: actual[key] for key in expected}, expected)

    def assert_tools(self, expected):
        tools = self.request("tools/list", {})["tools"]
        self.assertEqual({tool["name"] for tool in tools}, TOOLS | expected)
        for tool in tools:
            self.assertTrue(tool["annotations"]["readOnlyHint"])
            self.assertFalse(tool["annotations"]["destructiveHint"])

    def provider_upstream(self, routes, *, credential=None):
        calls = []

        class Provider(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def parse_request(self):
                parsed = super().parse_request()
                if parsed:
                    calls.append((
                        self.command, self.path, self.headers.get("X-Api-Key"),
                        self.headers.get("Authorization"), self.headers.get("X-Plex-Token"),
                    ))
                return parsed

            def do_GET(self):
                if self.path not in routes:
                    self.send_error(404)
                    return
                status, payload = routes[self.path]
                if self.headers.get("X-Api-Key") != credential:
                    status, payload = 401, {"message": f"{PRIVATE_LOG} {credential}"}
                body = json.dumps(payload).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        server = self.enterContext(ThreadingHTTPServer(("127.0.0.1", 0), Provider))
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(thread.join, 5)
        self.addCleanup(server.shutdown)
        return f"http://127.0.0.1:{server.server_port}", calls

    def test_prowlarr_status_and_history_only_return_safe_diagnostics(self):
        first_page = PROWLARR_HISTORY.format(page=1)
        second_page = PROWLARR_HISTORY.format(page=2)
        routes = {
            PROWLARR_STATUS: (200, [
                {"indexerId": 10, "disabledTill": "2099-01-01T00:00:00Z", "mostRecentFailure": HISTORY_DATE},
                {"indexerId": 11, "disabledTill": "2020-01-01T00:00:00Z", "mostRecentFailure": HISTORY_DATE},
                {"indexerId": 12, "disabledTill": PRIVATE_IP, "message": PRIVATE_LOG},
            ]),
            PROWLARR_HEALTH: (200, [
                {"type": "warning", "message": PRIVATE_LOG, "source": PRIVATE_FILE},
                {"type": "error", "message": PRIVATE_QUERY, "wikiUrl": f"https://{PRIVATE_IP}/"},
            ]),
            first_page: (200, page()),
            second_page: (200, page({
                "id": 21, "indexerId": 11, "eventType": "indexerQuery", "date": HISTORY_DATE,
                "successful": False, "sourceTitle": PRIVATE_RELEASE,
                "data": {"Query": PRIVATE_QUERY, "ElapsedTime": "137", "ErrorMessage": PRIVATE_LOG},
            }, number=2, total=11)),
        }
        prowlarr, calls = self.provider_upstream(routes, credential=PROWLARR_KEY)
        self.start({"PROWLARR_URL": prowlarr, "PROWLARR_TOKEN": PROWLARR_KEY})
        self.assert_tools(PROWLARR_TOOLS)

        status = self.report("prowlarr_status")
        self.assert_expected_fields(
            status, status_rows=3, disabled_now=1, past_failures=1, unknown_status_timestamps=1,
        )
        self.assertEqual(status["blocked"][0]["indexer_id"], 10)
        self.assertFalse(status["blocked_truncated"])
        self.assert_expected_fields(status["health"], total=2, warning=1, error=1)
        self.assert_expected_fields(
            self.report("prowlarr_history"), page=1, total=0, has_more=False, items=[],
        )
        history = self.report("prowlarr_history", {"page": 2})
        self.assert_expected_fields(history, page=2, total=11, has_more=False)
        event, = history["items"]
        self.assert_expected_fields(
            event, history_id=21, indexer_id=11, event_type="indexerQuery",
            date=HISTORY_DATE, successful=False, duration_ms=137,
        )
        self.assertCountEqual(calls, [
            ("GET", path, PROWLARR_KEY, None, None)
            for path in (PROWLARR_STATUS, PROWLARR_HEALTH, first_page, second_page)
        ])

        routes[second_page] = (401, {"message": f"{PRIVATE_LOG} {PROWLARR_KEY}"})
        result = self.call("prowlarr_history", {"page": 2})
        self.assertTrue(result["isError"])
        self.assert_private_data_absent(result)
        self.assertEqual(calls[-1], ("GET", second_page, PROWLARR_KEY, None, None))
        self.assertEqual(len(calls), 5)

    def test_invalid_prowlarr_history_arguments_never_contact_upstream(self):
        prowlarr, calls = self.provider_upstream({}, credential=PROWLARR_KEY)
        self.start({"PROWLARR_URL": prowlarr, "PROWLARR_TOKEN": PROWLARR_KEY})
        for arguments in ({"page": 0}, {"page": 65536}, {"page": PRIVATE_FILE}, {"query": PRIVATE_QUERY}):
            with self.subTest(arguments=arguments):
                result = self.exchange("tools/call", {"name": "prowlarr_history", "arguments": arguments})
                self.assertTrue("error" in result or result.get("result", {}).get("isError"))
                self.assert_private_data_absent(result)
        self.assertFalse(calls)

    def test_provider_outages_and_queue_failures_do_not_hide_independent_evidence(self):
        bridge, bridge_calls = self.provider_upstream({"/health": (503, {"message": PRIVATE_LOG})})
        ncore, ncore_calls = self.provider_upstream({"/health": (503, {
            "movies": 7, "last_success": LAST_SUCCESS, "error": PRIVATE_LOG, "source": PRIVATE_FILE,
        })})
        sonarr, sonarr_calls, sonarr_denied = self.upstream(
            {SONARR_QUEUE: page()}, header="X-Api-Key", credential=SONARR_TOKEN,
        )
        sonarr_denied.add(SONARR_QUEUE)
        radarr, radarr_calls, _ = self.upstream({
            RADARR_QUEUE: page({
                "title": PRIVATE_RELEASE, "status": "completed", "trackedDownloadState": "importPending",
                "trackedDownloadStatus": "warning", "outputPath": PRIVATE_FILE,
                "statusMessages": [{"title": PRIVATE_RELEASE, "messages": [PRIVATE_LOG]}],
            }, total=13),
        }, header="X-Api-Key", credential=RADARR_TOKEN)
        self.start({
            "CLOUD_BRIDGE_URL": bridge, "NCORE_LIST_URL": ncore,
            "SONARR_URL": sonarr, "SONARR_TOKEN": SONARR_TOKEN,
            "RADARR_URL": radarr, "RADARR_TOKEN": RADARR_TOKEN,
        })
        self.assert_tools({"cloud_bridge_status", "ncore_list_status"} | SONARR_TOOLS | RADARR_TOOLS)
        listing = self.report("ncore_list_status")
        self.assert_expected_fields(listing, healthy=False, movies=7, last_success=LAST_SUCCESS)
        self.assertGreater(listing["last_success_age_seconds"], 0)
        self.assertFalse(bridge_calls)
        self.assertFalse(sonarr_calls)
        self.assertFalse(radarr_calls)

        report = self.report("cloud_bridge_status")
        self.assert_expected_fields(report, health="unavailable", partial=True, attribution="unverified")
        self.assertEqual(report["queues"]["sonarr"]["status"], "unavailable")
        self.assert_expected_fields(
            report["queues"]["radarr"], status="ok", total=13, sampled=1, has_more=True,
            status_counts={"completed": 1}, reason_counts={"import_warning": 1},
        )
        for calls in (bridge_calls, ncore_calls):
            self.assertEqual(calls, [("GET", "/health", None, None, None)])
        self.assertEqual(sonarr_calls, [("GET", SONARR_QUEUE, SONARR_TOKEN, None, None)])
        self.assertEqual(radarr_calls, [("GET", RADARR_QUEUE, RADARR_TOKEN, None, None)])

    def test_healthy_providers_with_empty_and_disabled_queues(self):
        bridge, bridge_calls, _ = self.upstream({"/health": "ok"})
        ncore, ncore_calls = self.provider_upstream({
            "/health": (200, {"movies": 11, "last_success": LAST_SUCCESS}),
        })
        sonarr, sonarr_calls, _ = self.upstream(
            {SONARR_QUEUE: page()}, header="X-Api-Key", credential=SONARR_TOKEN,
        )
        self.start({
            "CLOUD_BRIDGE_URL": bridge, "NCORE_LIST_URL": ncore,
            "SONARR_URL": sonarr, "SONARR_TOKEN": SONARR_TOKEN,
        })
        self.assert_tools({"cloud_bridge_status", "ncore_list_status"} | SONARR_TOOLS)
        self.assert_expected_fields(self.report("ncore_list_status"), healthy=True, movies=11)
        report = self.report("cloud_bridge_status")
        self.assert_expected_fields(report, health="ok", partial=False, attribution="unverified")
        self.assert_expected_fields(
            report["queues"]["sonarr"], status="empty", total=0, sampled=0, has_more=False,
        )
        self.assertEqual(report["queues"]["radarr"]["status"], "disabled")
        self.assertEqual(bridge_calls, [("GET", "/health", None, None, None)])
        self.assertEqual(ncore_calls, [("GET", "/health", None, None, None)])
        self.assertEqual(sonarr_calls, [("GET", SONARR_QUEUE, SONARR_TOKEN, None, None)])
