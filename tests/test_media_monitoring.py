"""Verify read-only monitoring diagnostics against synthetic upstream APIs."""

import json
from urllib.parse import parse_qsl, urlsplit

from test_integrations import (
    GRAFANA_TOKEN, MediaMcpProcess, PRIVATE, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG, TOOLS,
)
from test_media_collections import (
    LOKI_PATH, METRIC_LABEL, PLEX_TOKEN, PROMETHEUS_PATH, query_path, vector,
)

PRIVATE_RULE = "Synthetic private rule and alert title"
PRIVATE_TARGET = "Synthetic private scrape target"
GRAFANA_RULES = "/api/prometheus/grafana/api/v1/rules?limit_alerts=0&compact=true"
GRAFANA_DASHBOARDS = "/api/search?type=dash-db&limit=100"
PROMETHEUS_TARGETS = "/api/v1/targets?state=active"
PROMETHEUS_ALERTS = "/api/v1/alerts"
ALERTMANAGER_ALERTS = "/api/v2/alerts"
FLODNI_QUERIES = {
    "timeouts_30m": "sum(increase(flodni_fuse_read_timeouts_total[30m]))",
    "confirmed_stalls_30m": 'sum(increase(flodni_read_stalls_total{confirmed="true"}[30m]))',
    "oldest_read_seconds": "max(flodni_fuse_oldest_in_flight_read_seconds)",
    "cache_used_bytes": "sum(flodni_warmup_cache_bytes)",
    "cache_quota_bytes": "sum(flodni_warmup_cache_quota_bytes)",
}


def loki_queries(service, window):
    selector = f'{{compose_service="{service}"}}'
    lines = f"sum(count_over_time({selector}[{window}m]))"
    pattern = f'sum(count_over_time({selector} |~ "(?i)error|timeout|fatal|panic" [{window}m]))'
    return lines, f"{pattern} or on() ({lines} * 0)"


class MediaMonitoring(MediaMcpProcess):
    def assert_private_data_absent(self, response):
        wire = json.dumps(response)
        for marker in (
            PRIVATE, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG, PRIVATE_RULE, PRIVATE_TARGET,
            GRAFANA_TOKEN, PLEX_TOKEN, METRIC_LABEL, "127.0.0.1",
            "count_over_time", "sum(increase", "flodni_fuse_oldest_in_flight_read_seconds",
        ):
            self.assertNotIn(marker, wire)

    def report(self, tool, arguments=None):
        result = self.call(tool, arguments)
        self.assert_private_data_absent(result)
        self.assertFalse(result.get("isError"), result)
        return result["structuredContent"]

    def assert_queries(self, calls, path, *queries):
        received = []
        for method, route, api_key, authorization, plex_token in calls:
            parts = urlsplit(route)
            self.assertEqual((method, parts.path), ("GET", path))
            self.assertEqual((api_key, authorization, plex_token), (None, None, None))
            received.append(parse_qsl(parts.query, keep_blank_values=True, strict_parsing=True))
        self.assertCountEqual(received, [[("query", query)] for query in queries])

    def test_grafana_reports_partial_overview_and_safe_alert_counts(self):
        rules = [{
            "name": PRIVATE_RULE, "state": state, "health": health,
            "query": PRIVATE_LOG, "labels": {"name": PRIVATE_IP},
        } for state, health in (
            ("inactive", "ok"), ("pending", "error"), ("firing", "ok"), (PRIVATE_LOG, PRIVATE_LOG),
        )]
        grafana, calls, denied = self.upstream({
            "/api/org": {"id": 13, "name": PRIVATE_RULE},
            "/api/health": {"database": "ok", "version": "11.1.1"},
            "/api/datasources": [{"url": f"http://{PRIVATE_IP}/"}],
            GRAFANA_DASHBOARDS: [{"title": PRIVATE_RULE}, {"title": PRIVATE_RULE}],
            GRAFANA_RULES: {"status": "success", "data": {"groups": [
                {"name": PRIVATE_RULE, "rules": rules}, {"name": PRIVATE_RULE, "rules": []},
            ]}},
        }, header="Authorization", credential=f"Bearer {GRAFANA_TOKEN}")
        denied.add("/api/datasources")
        self.start({"GRAFANA_URL": grafana, "GRAFANA_TOKEN": GRAFANA_TOKEN})
        definitions = self.request("tools/list", {})["tools"]
        self.assertEqual({tool["name"] for tool in definitions}, TOOLS | {"grafana_overview", "grafana_alerts"})
        for tool in definitions:
            self.assertTrue(tool["annotations"]["readOnlyHint"])
            self.assertFalse(tool["annotations"]["destructiveHint"])

        overview = self.report("grafana_overview")
        self.assertEqual(overview["name"], "grafana")
        self.assertEqual(overview["status"], "partial")
        self.assertIs(overview["authenticated"], True)
        self.assertEqual(overview["details"], {
            "datasources": "unauthorized", "dashboards_first_100": 2, "rule_groups": 2,
        })
        self.assertEqual(self.report("grafana_alerts"), {
            "groups": 2, "total": 4, "inactive": 1, "pending": 1, "firing": 1, "unknown": 1,
            "recovering": 0, "unhealthy": 1, "health_unknown": 1,
        })
        self.assertCountEqual(calls, [
            ("GET", path, None, f"Bearer {GRAFANA_TOKEN}", None) for path in (
                "/api/org", "/api/health", "/api/datasources", GRAFANA_DASHBOARDS, GRAFANA_RULES, GRAFANA_RULES,
            )
        ])

    def test_grafana_drops_ip_shaped_versions_and_caps_oversized_dashboard_pages(self):
        grafana, _, _ = self.upstream({
            "/api/org": {"id": 13},
            "/api/health": {"database": "ok", "version": f"v{PRIVATE_IP}-build"},
            "/api/datasources": [],
            GRAFANA_DASHBOARDS: [{"title": PRIVATE_RULE}] * 101,
            GRAFANA_RULES: {"status": "success", "data": {"groups": []}},
        }, header="Authorization", credential=f"Bearer {GRAFANA_TOKEN}")
        self.start({"GRAFANA_URL": grafana, "GRAFANA_TOKEN": GRAFANA_TOKEN})
        overview = self.report("grafana_overview")
        self.assertIsNone(overview["version"])
        self.assertEqual(overview["details"]["dashboards_first_100"], 100)

    def test_prometheus_targets_and_alertmanager_rollups_omit_names_and_annotations(self):
        targets = [{
            "health": health, "labels": {"job": PRIVATE_TARGET},
            "scrapeUrl": f"http://{PRIVATE_IP}/", "lastError": PRIVATE_LOG,
        } for health in ("up", "down", "unknown", PRIVATE_TARGET)]
        prometheus, prometheus_calls, _ = self.upstream({
            PROMETHEUS_TARGETS: {"status": "success", "data": {"activeTargets": targets}},
        })
        alerts = [{
            "status": {"state": state},
            "labels": {"severity": severity, "alertname": PRIVATE_RULE},
            "annotations": {"description": PRIVATE_LOG},
        } for state, severity in (
            ("active", "critical"), ("suppressed", "warning"), ("unprocessed", "critical"), (PRIVATE_LOG, PRIVATE_LOG),
        )]
        alertmanager, alertmanager_calls, _ = self.upstream({ALERTMANAGER_ALERTS: alerts})
        self.start({"PROMETHEUS_URL": prometheus, "ALERTMANAGER_URL": alertmanager})
        self.assertEqual(self.report("prometheus_targets"), {"total": 4, "up": 1, "down": 1, "unknown": 2})
        self.assertEqual(self.report("alertmanager_status"), {
            "total": 4, "active": 1, "active_watchdogs": 0, "suppressed": 1, "unprocessed": 1, "unknown": 1,
            "critical": 2, "warning": 1,
        })
        self.assertEqual(prometheus_calls, [("GET", PROMETHEUS_TARGETS, None, None, None)])
        self.assertEqual(alertmanager_calls, [("GET", ALERTMANAGER_ALERTS, None, None, None)])

    def test_prometheus_alerts_uses_fixed_read_and_returns_only_counts(self):
        alerts = [{
            "state": state,
            "labels": {"severity": severity, "alertname": name, "instance": PRIVATE_IP},
            "annotations": {"description": PRIVATE_LOG},
        } for state, severity, name in (
            ("firing", "critical", PRIVATE_RULE),
            ("pending", "warning", PRIVATE_RULE),
            ("firing", "none", "Watchdog"),
            ("pending", "none", "Watchdog"),
        )]
        prometheus, calls, _ = self.upstream({
            PROMETHEUS_ALERTS: {"status": "success", "data": {"alerts": alerts}},
        })
        self.start({"PROMETHEUS_URL": prometheus})
        self.assertEqual(self.report("prometheus_alerts"), {
            "total": 4, "firing": 2, "pending": 2, "firing_watchdogs": 1,
            "critical": 1, "warning": 1,
        })
        names = {tool["name"] for tool in self.request("tools/list", {})["tools"]}
        self.assertIn("prometheus_alerts", names)
        self.assertTrue(names.isdisjoint({
            "alertmanager_status", "grafana_alerts", "grafana_overview", "loki_media_summary",
        }))
        self.assertEqual(calls, [("GET", PROMETHEUS_ALERTS, None, None, None)])

    def test_fixed_flodni_metrics_distinguish_zero_no_data_and_invalid_responses(self):
        responses = {
            "timeouts_30m": vector("0"),
            "confirmed_stalls_30m": vector("2.25"),
            "oldest_read_seconds": vector(None),
            "cache_used_bytes": vector("2048"),
            "cache_quota_bytes": {"status": "error", "error": f"{PRIVATE_LOG} {PRIVATE_IP}"},
        }
        prometheus, calls, _ = self.upstream({
            query_path(PROMETHEUS_PATH, query): responses[field] for field, query in FLODNI_QUERIES.items()
        })
        self.start({"PROMETHEUS_URL": prometheus})
        self.assertEqual(self.report("prometheus_media_health"), {
            "timeouts_30m": 0, "confirmed_stalls_30m": 2.25, "oldest_read_seconds": None,
            "cache_used_bytes": 2048, "cache_quota_bytes": None, "partial": True,
            "no_data": ["oldest_read_seconds"], "unavailable": ["cache_quota_bytes"],
        })
        self.assert_queries(calls, PROMETHEUS_PATH, *FLODNI_QUERIES.values())

    def test_loki_accepts_only_fixed_queries_for_allowlisted_services_and_windows(self):
        expected = (
            ("plex", 30, vector(None), vector(None), {
                "lines": None, "pattern_matches": None, "partial": True,
                "no_data": ["lines", "pattern_matches"], "unavailable": [],
            }),
            ("flodni", 30, vector("50"), vector("0"), {
                "lines": 50, "pattern_matches": 0, "partial": False, "no_data": [], "unavailable": [],
            }),
            ("plex", 60, vector("17"), vector(None), {
                "lines": 17, "pattern_matches": None, "partial": True,
                "no_data": ["pattern_matches"], "unavailable": [],
            }),
            ("flodni", 5, vector("3"), vector("1.25"), {
                "lines": 3, "pattern_matches": None, "partial": True,
                "no_data": [], "unavailable": ["pattern_matches"],
            }),
        )
        routes, queries = {}, []
        for service, window, lines, pattern_matches, _ in expected:
            for query, response in zip(loki_queries(service, window), (lines, pattern_matches)):
                queries.append(query)
                path = query_path(LOKI_PATH, query)
                routes[path] = response
                # Rust form encoding leaves * literal and encodes ~.
                routes[path.replace("~", "%7E").replace("%2A", "*")] = response
        loki, calls, _ = self.upstream(routes)
        self.start({"LOKI_URL": loki})

        for arguments in (
            {}, {"service": PRIVATE_FILE}, {"service": "Flodni"}, {"service": "flodni", "window_minutes": 10},
            {"service": "flodni", "window_minutes": "30"}, {"service": "flodni", "query": PRIVATE_FILE},
        ):
            with self.subTest(arguments=arguments):
                result = self.exchange("tools/call", {"name": "loki_media_summary", "arguments": arguments})
                self.assertTrue("error" in result or result.get("result", {}).get("isError"))
                self.assert_private_data_absent(result)
        self.assertFalse(calls)

        for service, window, _, _, summary in expected:
            with self.subTest(service=service, window=window):
                arguments = {"service": service}
                if window != 30:
                    arguments["window_minutes"] = window
                self.assertEqual(self.report("loki_media_summary", arguments), {
                    "service": service, "window_minutes": window, **summary,
                })
        self.assert_queries(calls, LOKI_PATH, *queries)
