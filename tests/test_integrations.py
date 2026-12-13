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
PLEX_TOKEN = "fixture-plex-token"
TAUTULLI_KEY = "fixture-tautulli-key"
GRAFANA_TOOLS = {"grafana_overview", "grafana_alerts"}
PLEX_TOOLS = {"plex_sessions", "plex_item", "plex_search"}
TAUTULLI_TOOLS = {"tautulli_activity", "tautulli_history"}
PLEX_SESSIONS = "/status/sessions"
PLEX_ITEM = "/library/metadata/42"
TAUTULLI_ACTIVITY = "/api/v2?cmd=get_activity"
TAUTULLI_HISTORY = "/api/v2?cmd=get_history&length=10"
PRIVATE_FILE = "/srv/private-fixture/episode.mkv"
PRIVATE_IP = "192.0.2.31"
PRIVATE_EMAIL = "viewer@fixture.invalid"
PRIVATE_LOG = "fixture-private-worker-log"


@unittest.skipUnless(os.environ.get("MEDIA_MCP_BIN"), "set MEDIA_MCP_BIN to enable")
class MediaMcpProcess(unittest.TestCase):
    send = test_stdio.MediaMcpStdio.send

    def setUp(self):
        self.home = Path(self.enterContext(tempfile.TemporaryDirectory()))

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
                    self.headers.get("X-Plex-Token"),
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

    def exchange(self, method, params):
        self.request_id += 1
        self.send({"id": self.request_id, "method": method, "params": params})
        try:
            line = self.responses.get(timeout=15)
        except queue.Empty:
            self.fail(f"MCP request {method} timed out")
        self.assertIsNotNone(line, f"MCP closed stdout during {method}")
        response = json.loads(line)
        self.assertEqual(response.get("id"), self.request_id)
        return response

    def request(self, method, params):
        response = self.exchange(method, params)
        self.assertIn("result", response)
        return response["result"]

    def call(self, tool, arguments=None):
        return self.request("tools/call", {"name": tool, "arguments": arguments or {}})


class OptionalKeys(MediaMcpProcess):
    def test_public_checks_never_receive_optional_keys(self):
        lingarr, jobs, _ = self.upstream({"/api/version": {"currentVersion": "1.5.0"}})
        wizarr, users, _ = self.upstream({"/health": {"status": "ok"}})
        config = self.home / "services.toml"
        with config.open("w") as out:
            for name, origin in (("lingarr", lingarr), ("wizarr", wizarr)):
                (self.home / name).write_text(f"fixture-{name}-secret")
                print(f'[integrations.{name}]', 'enabled = true', f'url = "{origin}"',
                      f'api_key_file = "{name}"', sep="\n", file=out)
        self.start({"MEDIA_MCP_CONFIG": str(config)})
        names = {t["name"] for t in self.request("tools/list", {})["tools"]}
        self.assertTrue({"lingarr_queue", "wizarr_status"} <= names)
        for tool in ("media_connectivity", "media_diagnostics"):
            rows = self.call(tool)["structuredContent"]["services"]
            self.assertEqual(len(rows), 2)
            for row in rows:
                self.assertEqual(row["status"], "ok")
                self.assertIsNone(row["authenticated"])
        self.assertEqual(jobs, [("GET", "/api/version", None, None, None)] * 2)
        self.assertEqual(users, [("GET", "/health", None, None, None)] * 2)


class MediaIntegrations(MediaMcpProcess):
    def setUp(self):
        super().setUp()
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
                "/api/prometheus/grafana/api/v1/rules?limit_alerts=0&compact=true": {"data": {"groups": []}},
            },
            header="Authorization",
            credential=f"Bearer {GRAFANA_TOKEN}",
        )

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
        self.assertEqual({tool["name"] for tool in definitions}, TOOLS | GRAFANA_TOOLS | {
            "sonarr_missing", "sonarr_queue", "sonarr_history", "sonarr_episode", "media_trace_episode",
        })
        for tool in definitions:
            self.assertTrue(tool["annotations"]["readOnlyHint"])
        rows = self.connectivity()
        self.assertEqual(set(rows), {"sonarr", "grafana"})
        self.assert_service(rows["sonarr"], version="4.0.0")
        self.assert_service(rows["grafana"], version="11.0.0")
        self.assertEqual(
            self.sonarr_calls, [("GET", "/api/v3/system/status", SONARR_KEY, None, None)],
        )
        self.assertEqual(
            self.grafana_calls,
            [
                ("GET", "/api/org", None, f"Bearer {GRAFANA_TOKEN}", None),
                ("GET", "/api/health", None, f"Bearer {GRAFANA_TOKEN}", None),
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
        self.assertEqual(calls, [("GET", "/health", None, None, None)])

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


class MediaPlayback(MediaMcpProcess):
    def setUp(self):
        super().setUp()
        plex_episode = {
            "ratingKey": "42", "type": "episode", "title": "Synthetic Episode",
            "grandparentTitle": "Synthetic Show", "parentIndex": 2, "index": 3,
            "duration": 1200000, "viewOffset": 360000,
            "User": {"title": "Synthetic Viewer", "email": PRIVATE_EMAIL},
            "Player": {"state": "playing", "address": PRIVATE_IP},
            "Session": {"bandwidth": 4200},
            "TranscodeSession": {
                "videoDecision": "transcode", "audioDecision": "copy", "subtitleDecision": "burn",
                "videoCodec": "h264", "speed": 0.9,
            },
            "Media": [{
                "id": 1001, "container": "mkv", "videoCodec": "hevc", "audioCodec": "aac",
                "Part": [{"file": PRIVATE_FILE, "key": PRIVATE_FILE, "token": PLEX_TOKEN}],
            }],
        }
        plex_movie = {
            "ratingKey": "43", "type": "movie", "title": "Synthetic Movie",
            "User": {"title": PRIVATE_EMAIL}, "Player": {"state": "paused"},
            "Media": [{"Part": [{"decision": "directplay"}]}],
        }
        self.plex_routes = {
            PLEX_SESSIONS: {"MediaContainer": {"size": 2, "Metadata": [plex_episode, plex_movie]}},
            PLEX_ITEM: {"MediaContainer": {"size": 1, "Metadata": [plex_episode]}},
        }
        self.plex_url, self.plex_calls, self.plex_denied = self.upstream(
            self.plex_routes, header="X-Plex-Token", credential=PLEX_TOKEN,
        )
        self.plex_environment = {"PLEX_URL": self.plex_url, "PLEX_TOKEN": PLEX_TOKEN}

        tautulli_episode = {
            "rating_key": "42", "media_type": "episode", "title": "Synthetic Episode",
            "grandparent_title": "Synthetic Show", "parent_media_index": "2", "media_index": "3",
            "friendly_name": "Synthetic Viewer", "state": "playing",
            "view_offset": "360000", "duration": "1200000", "bandwidth": "4200",
            "transcode_decision": "transcode", "stream_video_decision": "transcode",
            "stream_audio_decision": "copy", "stream_subtitle_decision": "burn",
            "video_codec": "hevc", "stream_video_codec": "h264", "transcode_speed": "0.9",
            "ip_address": PRIVATE_IP,
            "user": PRIVATE_EMAIL, "file": PRIVATE_FILE, "log": PRIVATE_LOG, "apikey": TAUTULLI_KEY,
        }
        recent_row = {
            **tautulli_episode, "transcode_decision": "copy",
            "started": 1700000000, "stopped": 1700000200,
        }
        self.tautulli_routes = {
            TAUTULLI_ACTIVITY: self.tautulli_response({
                "stream_count": "1", "sessions": [tautulli_episode],
            }),
            TAUTULLI_HISTORY: self.tautulli_response({
                "recordsTotal": 35, "recordsFiltered": 25,
                "data": [{**recent_row, "rating_key": str(42 + index)} for index in range(12)],
            }),
        }
        self.tautulli_url, self.tautulli_calls, self.tautulli_denied = self.upstream(
            self.tautulli_routes, header="X-Api-Key", credential=TAUTULLI_KEY,
        )
        self.tautulli_environment = {
            "TAUTULLI_URL": self.tautulli_url,
            "TAUTULLI_TOKEN": TAUTULLI_KEY,
        }

    @staticmethod
    def tautulli_response(data, *, result="success", message=None):
        return {"response": {"result": result, "message": message, "data": data}}

    def assert_playback_private_data_absent(self, response):
        wire = json.dumps(response)
        for marker in (
            PRIVATE, PRIVATE_FILE, PRIVATE_IP, PRIVATE_EMAIL, PRIVATE_LOG,
            PLEX_TOKEN, TAUTULLI_KEY, self.plex_url, self.tautulli_url,
        ):
            self.assertNotIn(marker, wire)

    def playback(self, tool, arguments=None):
        result = self.call(tool, arguments)
        self.assert_playback_private_data_absent(result)
        self.assertFalse(result.get("isError"), result)
        return result["structuredContent"]

    def assert_episode(self, episode):
        self.assertEqual(episode["rating_key"], 42)
        self.assertEqual(episode["title"], "Synthetic Episode")
        self.assertEqual(episode["show_title"], "Synthetic Show")
        self.assertEqual(episode["season_number"], 2)
        self.assertEqual(episode["episode_number"], 3)

    def assert_live_episode(self, episode):
        self.assert_episode(episode)
        self.assertEqual(episode["viewer"], "Synthetic Viewer")
        self.assertEqual(episode["state"], "playing")
        self.assertEqual(episode["decision"], "transcode")
        self.assertEqual(episode["video_decision"], "transcode")
        self.assertEqual(episode["audio_decision"], "copy")
        self.assertEqual(episode["subtitle_decision"], "burn")
        self.assertEqual(episode["stream_video_codec"], "h264")
        self.assertAlmostEqual(episode["transcode_speed"], 0.9)
        self.assertEqual(episode["position_ms"], 360000)
        self.assertEqual(episode["duration_ms"], 1200000)
        self.assertEqual(episode["bandwidth_kbps"], 4200)

    def test_search_encodes_title_and_only_returns_numeric_external_ids(self):
        path = ("/library/all?type=2&title=A+%26+B&X-Plex-Container-Start=10"
                "&X-Plex-Container-Size=10&includeGuids=1")
        self.plex_routes[path] = {"MediaContainer": {
            "offset": 10, "totalSize": 11, "size": 1, "Metadata": [{
                "type": "show", "ratingKey": "48", "title": "A & B",
                "Guid": [{"id": "tvdb://817"}, {"id": "tmdb://" + PRIVATE}],
                "Location": [{"path": PRIVATE_FILE}],
            }],
        }}
        self.start(self.plex_environment)
        page = self.playback("plex_search", {"title": "A & B", "page": 2, "kind": "show"})
        self.assertEqual(page["total"], 11)
        self.assertFalse(page["has_more"])
        self.assertEqual(page["items"][0]["tvdb_id"], 817)
        self.assertIsNone(page["items"][0]["tmdb_id"])
        for bad in [{"title": "  "}, {"page": 0}, {"title": "X" * 121},
                    {"title": PRIVATE_FILE}, {"kind": "clip"}, {"url": PRIVATE}]:
            response = self.call("plex_search", {"title": "A", "kind": "movie", **bad})
            self.assertTrue(response.get("isError"))
            self.assert_playback_private_data_absent(response)
        self.assertEqual(len(self.plex_calls), 1)

    def test_empty_plex_search_does_not_require_optional_pagination_fields(self):
        path = ("/library/all?type=1&title=None&X-Plex-Container-Start=0"
                "&X-Plex-Container-Size=10&includeGuids=1")
        self.plex_routes[path] = {"MediaContainer": {"size": 0}}
        self.start(self.plex_environment)
        result = self.playback("plex_search", {"title": "None", "kind": "movie"})
        self.assertEqual(result, {"total": 0, "has_more": False, "items": [], "page": 1})

    def test_reflected_credential_is_removed_from_display_fields(self):
        item = self.plex_routes[PLEX_ITEM]["MediaContainer"]["Metadata"][0]
        item["title"] = f"Title {PLEX_TOKEN}"
        self.start(self.plex_environment)
        self.assertIsNone(self.playback("plex_item", {"rating_key": 42})["title"])

    def test_playback_routes_preserve_evidence_and_isolate_credentials(self):
        self.start({**self.plex_environment, **self.tautulli_environment})
        definitions = self.request("tools/list", {})["tools"]
        self.assertEqual({tool["name"] for tool in definitions}, TOOLS | PLEX_TOOLS | TAUTULLI_TOOLS)
        item_tool = next(tool for tool in definitions if tool["name"] == "plex_item")
        self.assertEqual(item_tool["inputSchema"]["required"], ["rating_key"])
        self.assertEqual(item_tool["inputSchema"]["properties"]["rating_key"]["type"], "integer")
        for tool in definitions:
            self.assertTrue(tool["annotations"]["readOnlyHint"])
            self.assertFalse(tool["annotations"]["destructiveHint"])

        plex = self.playback("plex_sessions")
        self.assertEqual(plex["total"], 2)
        self.assertFalse(plex["truncated"])
        episode, movie = plex["sessions"]
        self.assert_live_episode(episode)
        self.assertEqual(movie["title"], "Synthetic Movie")
        self.assertEqual(movie["state"], "paused")
        self.assertEqual(movie["decision"], "direct_play")
        self.assertIsNone(movie.get("viewer"))

        item = self.playback("plex_item", {"rating_key": 42})
        self.assert_episode(item)
        self.assertEqual(item["media_type"], "episode")
        version, = item["versions"]
        self.assertEqual(version["media_id"], 1001)
        self.assertEqual(version["container"], "mkv")
        self.assertEqual(version["video_codec"], "hevc")
        self.assertEqual(version["audio_codec"], "aac")

        activity = self.playback("tautulli_activity")
        self.assertEqual(activity["total"], 1)
        self.assertFalse(activity["truncated"])
        active, = activity["sessions"]
        self.assert_live_episode(active)
        self.assertEqual(active["source"]["video_codec"], "hevc")

        history = self.playback("tautulli_history")
        self.assertEqual(history["total"], 25)
        self.assertTrue(history["truncated"])
        self.assertEqual(len(history["history"]), 10)
        latest = history["history"][0]
        self.assert_episode(latest)
        self.assertEqual(latest["viewer"], "Synthetic Viewer")
        self.assertEqual(latest["decision"], "direct_stream")
        self.assertEqual(latest["started_at"], 1700000000)
        self.assertEqual(latest["stopped_at"], 1700000200)

        self.assertEqual(self.plex_calls, [
            ("GET", PLEX_SESSIONS, None, None, PLEX_TOKEN),
            ("GET", PLEX_ITEM, None, None, PLEX_TOKEN),
        ])
        self.assertEqual(self.tautulli_calls, [
            ("GET", TAUTULLI_ACTIVITY, TAUTULLI_KEY, None, None),
            ("GET", TAUTULLI_HISTORY, TAUTULLI_KEY, None, None),
        ])

    def test_playback_tool_discovery_requires_each_integration(self):
        for environment, enabled, disabled in (
            (self.plex_environment, PLEX_TOOLS, TAUTULLI_TOOLS),
            (self.tautulli_environment, TAUTULLI_TOOLS, PLEX_TOOLS),
        ):
            with self.subTest(enabled=enabled):
                self.start(environment)
                definitions = self.request("tools/list", {})["tools"]
                self.assertEqual({tool["name"] for tool in definitions}, TOOLS | enabled)
                for tool in sorted(disabled):
                    arguments = {"rating_key": 42} if tool == "plex_item" else {}
                    result = self.exchange("tools/call", {"name": tool, "arguments": arguments})
                    self.assertIn("error", result)
                    self.assert_playback_private_data_absent(result)
        self.assertFalse(self.plex_calls)
        self.assertFalse(self.tautulli_calls)

    def test_invalid_plex_rating_keys_are_rejected_without_upstream_requests(self):
        self.start(self.plex_environment)
        invalid = (
            {}, {"rating_key": None}, {"rating_key": True}, {"rating_key": 0},
            {"rating_key": -1}, {"rating_key": 4294967296}, {"rating_key": 42.5},
            {"rating_key": "42"}, {"rating_key": PRIVATE_FILE},
            {"rating_key": 42, "path": PRIVATE_FILE},
        )
        for arguments in invalid:
            with self.subTest(arguments=arguments):
                response = self.exchange("tools/call", {"name": "plex_item", "arguments": arguments})
                self.assertTrue("error" in response or response.get("result", {}).get("isError"))
                self.assert_playback_private_data_absent(response)
        self.assertFalse(self.plex_calls)

    def test_upstream_http_and_api_errors_are_redacted(self):
        self.plex_denied.add(PLEX_SESSIONS)
        self.tautulli_routes[TAUTULLI_HISTORY] = self.tautulli_response(
            {"raw": PRIVATE_LOG}, result="error", message=f"{PRIVATE_FILE} {TAUTULLI_KEY}",
        )
        self.start({**self.plex_environment, **self.tautulli_environment})
        for tool in ("plex_sessions", "tautulli_history"):
            with self.subTest(tool=tool):
                result = self.call(tool)
                self.assertTrue(result["isError"])
                self.assert_playback_private_data_absent(result)
        self.assert_live_episode(self.playback("tautulli_activity")["sessions"][0])

    def test_valid_empty_and_malformed_playback_responses_are_distinct(self):
        self.plex_routes[PLEX_SESSIONS] = {"MediaContainer": {"size": 0}}
        self.tautulli_routes[TAUTULLI_ACTIVITY] = self.tautulli_response({
            "stream_count": "0", "sessions": [],
        })
        self.start({**self.plex_environment, **self.tautulli_environment})
        for tool in ("plex_sessions", "tautulli_activity"):
            with self.subTest(tool=tool):
                report = self.playback(tool)
                self.assertEqual(report["total"], 0)
                self.assertEqual(report["sessions"], [])
                self.assertFalse(report["truncated"])

        self.plex_routes[PLEX_SESSIONS] = PRIVATE_FILE
        self.tautulli_routes[TAUTULLI_ACTIVITY] = self.tautulli_response({
            "stream_count": "1", "sessions": {"raw": PRIVATE_LOG},
        })
        for tool in ("plex_sessions", "tautulli_activity"):
            with self.subTest(tool=tool):
                result = self.call(tool)
                self.assertTrue(result["isError"])
                self.assert_playback_private_data_absent(result)
