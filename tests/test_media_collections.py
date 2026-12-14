"""Verify Kometa diagnostics over stdio with synthetic upstream APIs."""

import json
import os
from pathlib import Path
import subprocess
from urllib.parse import parse_qsl, urlencode, urlsplit

from test_integrations import (
    MediaMcpProcess, PLEX_TOOLS, PRIVATE, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG, TOOLS,
)

PLEX_TOKEN = "fixture-kometa-plex-token"
METRIC_LABEL = "synthetic-private-container-label"
COLLECTION_TITLE = "Synthetic private collection name"
PROMETHEUS_TOOLS = {"prometheus_targets", "prometheus_alerts", "prometheus_media_health"}
LOKI_TOOLS = {"loki_media_summary"}
PROMETHEUS_PATH = "/api/v1/query"
LOKI_PATH = "/loki/api/v1/query"
PLEX_COLLECTIONS = "/library/all?type=18&X-Plex-Container-Start=0&X-Plex-Container-Size=10"
AGE_QUERY = 'min(time() - container_last_seen{container_label_com_docker_compose_service="kometa"})'
START_QUERY = 'sum(count_over_time({compose_service="kometa"} |~ "Starting ([0-9]{1,2}:[0-9]{2} )?Run" [24h]))'
FINISH_QUERY = 'sum(count_over_time({compose_service="kometa"} |~ "Finished ([0-9]{1,2}:[0-9]{2} )?Run" [24h]))'


def query_path(path, query):
    return f"{path}?{urlencode([('query', query)])}"


def vector(value):
    result = []
    if value is not None:
        result.append({
            "metric": {
                "container": METRIC_LABEL, "instance": PRIVATE_IP,
                "filename": PRIVATE_FILE, "private_token": PLEX_TOKEN,
            },
            "value": [1700000000, value],
        })
    return {"status": "success", "data": {"resultType": "vector", "result": result}}


class MediaCollections(MediaMcpProcess):
    def setUp(self):
        super().setUp()
        self.prometheus_routes = {query_path(PROMETHEUS_PATH, AGE_QUERY): vector("12.75")}
        self.loki_routes = {}
        self.set_loki_result(START_QUERY, vector("3"))
        self.set_loki_result(FINISH_QUERY, vector("2"))
        self.prometheus, self.prometheus_calls, _ = self.upstream(self.prometheus_routes)
        self.loki, self.loki_calls, _ = self.upstream(self.loki_routes)
        self.plex_routes = {
            PLEX_COLLECTIONS: {"MediaContainer": {
                "size": 10, "totalSize": 42, "Metadata": [
                    {"type": "collection", "title": f"{COLLECTION_TITLE} {index}", "key": PRIVATE_FILE}
                    for index in range(10)
                ],
            }},
        }
        self.plex, self.plex_calls, self.plex_denied = self.upstream(
            self.plex_routes, header="X-Plex-Token", credential=PLEX_TOKEN,
        )
        self.plex_environment = {"PLEX_URL": self.plex, "PLEX_TOKEN": PLEX_TOKEN}

    def set_loki_result(self, query, payload):
        path = query_path(LOKI_PATH, query)
        self.loki_routes[path] = payload
        # Equivalent form encoding for the regular-expression operator.
        self.loki_routes[path.replace("~", "%7E")] = payload

    def assert_private_data_absent(self, response):
        wire = json.dumps(response)
        for marker in (
            PRIVATE, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG, METRIC_LABEL, COLLECTION_TITLE,
            PLEX_TOKEN, self.prometheus, self.loki, self.plex, "count_over_time", "container_last_seen",
        ):
            self.assertNotIn(marker, wire)

    def status(self):
        result = self.call("kometa_status")
        self.assert_private_data_absent(result)
        self.assertFalse(result.get("isError"), result)
        return result["structuredContent"]

    def assert_queries(self, calls, path, *queries):
        received = []
        for method, route, api_key, authorization, plex_token in calls:
            parts = urlsplit(route)
            self.assertEqual((method, parts.path), ("GET", path))
            self.assertEqual((api_key, authorization, plex_token), (None, None, None))
            self.assertTrue(parts.query)
            received.append(parse_qsl(parts.query, keep_blank_values=True, strict_parsing=True))
        self.assertCountEqual(received, [[("query", query)] for query in queries])

    def test_configured_providers_report_counts_without_metric_or_collection_labels(self):
        self.start({"PROMETHEUS_URL": self.prometheus, "LOKI_URL": self.loki, **self.plex_environment})
        definitions = self.request("tools/list", {})["tools"]
        self.assertEqual(
            {tool["name"] for tool in definitions},
            TOOLS | PLEX_TOOLS | PROMETHEUS_TOOLS | LOKI_TOOLS | {"kometa_status"},
        )
        tool = next(tool for tool in definitions if tool["name"] == "kometa_status")
        self.assertTrue(tool["annotations"]["readOnlyHint"])
        self.assertFalse(tool["annotations"]["destructiveHint"])

        self.assertEqual(self.status(), {
            "partial": False,
            "prometheus": {"status": "ok", "container_age_seconds": 12.75},
            "loki": {"status": "ok", "starts_24h": 3, "finishes_24h": 2},
            "plex": {"status": "ok", "collections": 42},
        })
        self.assert_queries(self.prometheus_calls, PROMETHEUS_PATH, AGE_QUERY)
        self.assert_queries(self.loki_calls, LOKI_PATH, START_QUERY, FINISH_QUERY)
        self.assertEqual(self.plex_calls, [("GET", PLEX_COLLECTIONS, None, None, PLEX_TOKEN)])

    def test_first_plex_page_with_no_total_size_never_undercounts(self):
        self.start({"PROMETHEUS_URL": self.prometheus, **self.plex_environment})
        self.plex_routes[PLEX_COLLECTIONS] = {"MediaContainer": {"size": 0}}
        self.assertEqual(self.status()["plex"], {"status": "ok", "collections": 0})
        self.plex_routes[PLEX_COLLECTIONS] = {"MediaContainer": {
            "size": 1, "Metadata": [{"type": "collection", "title": COLLECTION_TITLE}],
        }}
        self.assertEqual(self.status()["plex"], {"status": "no_data", "collections": None})
        self.plex_routes[PLEX_COLLECTIONS] = {"MediaContainer": {"size": 0, "offset": 1}}
        self.assertEqual(self.status()["plex"], {"status": "unavailable", "collections": None})

    def test_no_data_and_unavailable_sources_preserve_available_counts(self):
        self.prometheus_routes[query_path(PROMETHEUS_PATH, AGE_QUERY)] = vector(None)
        self.set_loki_result(FINISH_QUERY, vector(None))
        self.plex_denied.add(PLEX_COLLECTIONS)
        self.start({"PROMETHEUS_URL": self.prometheus, "LOKI_URL": self.loki, **self.plex_environment})
        self.assertEqual(self.status(), {
            "partial": True,
            "prometheus": {"status": "no_data", "container_age_seconds": None},
            "loki": {"status": "partial", "starts_24h": 3, "finishes_24h": None},
            "plex": {"status": "unavailable", "collections": None},
        })
        self.assert_queries(self.prometheus_calls, PROMETHEUS_PATH, AGE_QUERY)
        self.assert_queries(self.loki_calls, LOKI_PATH, START_QUERY, FINISH_QUERY)
        self.assertEqual(self.plex_calls, [("GET", PLEX_COLLECTIONS, None, None, PLEX_TOKEN)])

    def test_each_metrics_provider_enables_the_tool_without_plex(self):
        self.set_loki_result(START_QUERY, vector(None))
        self.set_loki_result(FINISH_QUERY, vector(None))
        for name, origin in (("prometheus", self.prometheus), ("loki", self.loki)):
            with self.subTest(provider=name):
                self.start({f"{name.upper()}_URL": origin})
                tools = self.request("tools/list", {})["tools"]
                provider_tools = PROMETHEUS_TOOLS if name == "prometheus" else LOKI_TOOLS
                self.assertEqual({tool["name"] for tool in tools}, TOOLS | provider_tools | {"kometa_status"})
                status = self.status()
                self.assertEqual(status["plex"], {"status": "disabled", "collections": None})
                if name == "prometheus":
                    self.assertEqual(status["prometheus"], {"status": "ok", "container_age_seconds": 12.75})
                    self.assertEqual(status["loki"], {"status": "disabled", "starts_24h": None, "finishes_24h": None})
                else:
                    self.assertEqual(status["prometheus"], {"status": "disabled", "container_age_seconds": None})
                    self.assertEqual(status["loki"], {"status": "no_data", "starts_24h": None, "finishes_24h": None})
        self.assert_queries(self.prometheus_calls, PROMETHEUS_PATH, AGE_QUERY)
        self.assert_queries(self.loki_calls, LOKI_PATH, START_QUERY, FINISH_QUERY)
        self.assertFalse(self.plex_calls)

    def test_plex_alone_does_not_expose_kometa_status(self):
        self.start(self.plex_environment)
        tools = self.request("tools/list", {})["tools"]
        self.assertEqual({tool["name"] for tool in tools}, TOOLS | PLEX_TOOLS)
        result = self.exchange("tools/call", {"name": "kometa_status", "arguments": {}})
        self.assertIn("error", result)
        self.assert_private_data_absent(result)
        self.assertFalse(self.plex_calls)

    def test_plex_configuration_without_credentials_never_contacts_upstream(self):
        binary = Path(os.environ["MEDIA_MCP_BIN"]).resolve()
        process = subprocess.run(
            [binary], input="", text=True, capture_output=True, timeout=5,
            env={"HOME": str(self.home), "PROMETHEUS_URL": self.prometheus, "PLEX_URL": self.plex},
        )
        self.assertNotEqual(process.returncode, 0)
        self.assertIn("enabled integration needs a credential", process.stderr)
        self.assert_private_data_absent({"stdout": process.stdout, "stderr": process.stderr})
        self.assertFalse(self.prometheus_calls)
        self.assertFalse(self.plex_calls)
