"""Protect the reviewed operation list across provider and lifecycle changes."""

import json

from actions_engine import ActionServer, ProviderResponse
from test_integrations import MediaMcpProcess


MONITORING = {
    "sonarr_set_episode_monitored", "sonarr_set_series_monitored", "radarr_set_movie_monitored",
}
IMPACTFUL = {
    "sonarr_refresh_series", "radarr_refresh_movie", "sonarr_search_episode",
    "sonarr_search_season", "radarr_search_movie", "sonarr_add_series", "radarr_add_movie",
    "seerr_request_movie", "seerr_request_season", "seerr_approve_request",
    "seerr_decline_request", "bazarr_search_movie_subtitles",
    "bazarr_search_episode_subtitles", "lingarr_cancel_translation",
    "flodni_probe_movie", "flodni_probe_episode", "flodni_scrape_movie",
    "flodni_scrape_episode", "plex_refresh_metadata",
}
ADVISORY = {
    "media_replace_release", "media_delete_item", "bazarr_download_subtitles",
    "lingarr_start_translation", "lingarr_retry_translation", "flodni_retry_warmup",
    "flodni_evict_cache_item", "flodni_repair_library_item", "plex_scan_library_path",
    "plex_fix_match", "plex_stop_session", "wizarr_create_invitation", "wizarr_revoke_invitation",
}
LIFECYCLE = {
    "action_catalogue", "action_status", "action_verify", "action_execute",
    "action_follow_up", "action_summary",
}


class MediaActionCatalogue(ActionServer):
    def setUp(self):
        super().setUp()
        self.provider = self.mock_provider(lambda _: ProviderResponse(500, {}))
        self.operations = MONITORING | IMPACTFUL | ADVISORY
        settings = {}
        for service in ("sonarr", "radarr", "seerr", "bazarr", "lingarr", "flodni", "plex"):
            entry = {
                "url": self.provider.url,
                "api_key_file": self.secret_file(f"{service}.key", f"synthetic-{service}-catalogue"),
            }
            if service in ("sonarr", "radarr"):
                entry.update(root_folder_id=3, quality_profile_id=5)
            if service == "seerr":
                entry["requester_id"] = 2
            settings[service] = entry
        self.settings = settings
        self.start(self.config(sorted(self.operations), **settings))

    def test_explicit_chat_policy_promotes_all_thirteen_without_changing_the_tool_count(self):
        self.stop()
        for service in ("wizarr", "recovery"):
            self.settings[service] = {
                "url": self.provider.url,
                "api_key_file": self.secret_file(f"{service}.key", f"synthetic-{service}-catalogue"),
            }
        self.settings["wizarr"]["invitation_origin"] = "https://join.example.test"
        self.start('approval = "chatgpt"\nexecute_l3 = ' + json.dumps(sorted(ADVISORY)) + "\n"
                   + self.config(sorted(self.operations), **self.settings))
        tools = self.request("tools/list", {})["tools"]
        self.assertCountEqual([tool["name"] for tool in tools],
                              (self.operations | LIFECYCLE | {"action_confirm_execute"}) - {"action_execute"})
        self.assertEqual(len(tools), 41)
        entries = self.call("action_catalogue")["structuredContent"]["operations"]
        self.assertEqual(len(entries), 35)
        self.assertTrue(all(op["executable"] and not op["requires_local_approval"] for op in entries))
        self.assertEqual({e["name"] for e in entries if e["risk"] == "L3"}, ADVISORY)
        self.assertEqual(self.provider.requests, [])

    def test_complete_allowlist_is_exact_and_all_changes_need_local_approval(self):
        definitions = self.request("tools/list", {})["tools"]
        self.assertCountEqual([tool["name"] for tool in definitions], self.operations | LIFECYCLE)
        tools = {item["name"]: item for item in definitions}
        entries = self.call("action_catalogue")["structuredContent"]["operations"]
        self.assertCountEqual([item["name"] for item in entries], self.operations)
        for entry in entries:
            name = entry["name"]
            with self.subTest(operation=name):
                self.assertEqual(entry["risk"], "L3" if name in ADVISORY else
                                 "L1" if name in MONITORING else "L2")
                self.assertIs(entry["executable"], name not in ADVISORY)
                self.assertIs(entry.get("requires_local_approval", False), name not in ADVISORY)
                self.assertEqual(tools[name]["annotations"]["readOnlyHint"], name in ADVISORY)
                self.assertNotIn("plan_id", entry)
                schema = tools[name]["inputSchema"]
                self.assertIs(schema["additionalProperties"], False)
                self.assertIn("target_id", schema["required"])
                self.assertTrue(set(schema["properties"]) <= {"target_id", "monitored", "season"})
        execute = tools["action_execute"]
        self.assertEqual(set(execute["inputSchema"]["properties"]), {"plan_id"})
        self.assertIs(execute["annotations"]["destructiveHint"], True)
        self.assertIs(execute["annotations"]["idempotentHint"], False)
        self.assertEqual(self.provider.requests, [])

    def test_every_advisory_remains_inert_alongside_executable_operations(self):
        for name in sorted(ADVISORY):
            with self.subTest(operation=name):
                response = self.call(name, {"target_id": 88})["structuredContent"]
                self.assertFalse(response["executable"])
                self.assertFalse(response["target_verified"])
                self.assertNotIn("plan_id", response)
                override = self.call(name, {"target_id": 88, "confirm": True})
                self.assertTrue(override["isError"])
                denied = self.call("action_execute", {"plan_id": name})
                self.assertTrue(denied["isError"])
        self.assertEqual(self.call("action_summary")["structuredContent"]["retained_plans"]["total"], 0)
        self.assertEqual(self.provider.requests, [])

    def test_untrusted_arguments_cannot_select_an_alternate_route_or_bypass_local_review(self):
        private = "synthetic-private-catalogue-input"
        for name in sorted(MONITORING | IMPACTFUL):
            with self.subTest(operation=name):
                response = self.call(name, {
                    "target_id": 1, "approved": True, "url": private, "path": private,
                })
                self.assertTrue(response["isError"])
                self.assertNotIn(private, json.dumps(response))
        self.assertEqual(self.provider.requests, [])


class MediaDiagnosticCatalogue(MediaMcpProcess):
    def test_all_diagnostics_stay_disjoint_from_the_owner_catalogue(self):
        origin, traffic, _ = self.upstream({})
        keyed = (
            "flodni", "plex", "sonarr", "radarr", "prowlarr", "bazarr", "seerr",
            "tautulli", "wizarr", "lingarr", "grafana",
        )
        public = (
            "cloud-bridge", "ncore-list", "flaresolverr", "browser", "rsshub",
            "prometheus", "loki", "alertmanager", "blackbox", "cadvisor", "alloy",
            "cloudflared", "grafana-mcp", "exportarr-sonarr", "exportarr-radarr",
            "exportarr-prowlarr",
        )
        env = {}
        for service in keyed + public:
            prefix = service.upper().replace("-", "_")
            env[f"{prefix}_URL"] = origin
            if service in keyed:
                env[f"{prefix}_TOKEN"] = f"synthetic-diagnostics-{service}"
        self.start(env)
        rows = self.call("media_integrations")["structuredContent"]["services"]
        self.assertCountEqual([row["name"] for row in rows if row["enabled"]], keyed + public)
        tools = self.request("tools/list", {})["tools"]
        names = {tool["name"] for tool in tools}
        self.assertEqual(len(names), 46)
        self.assertTrue(names.isdisjoint(MONITORING | IMPACTFUL | ADVISORY | LIFECYCLE))
        for tool in tools:
            with self.subTest(tool=tool["name"]):
                self.assertTrue(tool["annotations"]["readOnlyHint"])
                self.assertFalse(tool["annotations"]["destructiveHint"])
        for name in sorted(MONITORING | IMPACTFUL | ADVISORY | LIFECYCLE):
            with self.subTest(unavailable=name):
                result = self.exchange("tools/call", {"name": name, "arguments": {}})
                self.assertIn("error", result)
        self.assertEqual(traffic, [])
