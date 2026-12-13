"""Verify exact Plex refresh requests and preserve uncertainty after acknowledgment."""

import json
import time

from action_support import ACTION_TOKEN
from actions_engine import ActionServer, ProviderResponse

REFRESH = "plex_refresh_metadata"
MOVIE_ARGS = {"target_id": 42}
EPISODE_ARGS = {"target_id": 43}
ITEM = "/library/metadata"
KEY = "synthetic-plex-write-key_21"
MACHINE = "synthetic-private-plex-machine_21"
PRIVATE_TITLE = "synthetic-private-plex-title_21"
PRIVATE_PATH = "/synthetic-private-plex-library/video.mkv"
MOVIE_GUID = "plex://movie/synthetic-private-guid_21"
EPISODE_GUID = "plex://episode/synthetic-private-guid_21"
SECTION_UUID = "70cb5089-b165-429b-809a-9e0a31493abf"


class MediaActionPlex(ActionServer):
    def setUp(self):
        super().setUp()
        self.machine = MACHINE
        self.movie = {
            "ratingKey": "42", "key": f"{ITEM}/42", "type": "movie", "guid": MOVIE_GUID,
            "title": PRIVATE_TITLE, "updatedAt": 1750000000,
            "Media": [{"Part": [{"file": PRIVATE_PATH}]}],
        }
        self.episode = {
            **self.movie, "ratingKey": "43", "key": f"{ITEM}/43", "type": "episode",
            "guid": EPISODE_GUID, "parentRatingKey": "51", "grandparentRatingKey": "50",
            "parentIndex": 0, "index": 2,
        }
        self.items = {
            42: {"size": 1, "librarySectionID": 4, "librarySectionUUID": SECTION_UUID,
                 "identifier": "com.plexapp.plugins.library", "Metadata": [self.movie]},
            43: {"size": 1, "librarySectionID": 5, "Metadata": [self.episode]},
        }
        self.refresh_response = ProviderResponse(200, None)
        self.plex = self.mock_provider(self.respond)
        self.ready_file = self.home / "ready.json"
        self.ready_file.write_text(json.dumps({
            "observed_at": int(time.time()), "playback_idle": True,
            "storage_healthy": True, "maintenance_clear": True,
        }), encoding="utf-8")
        self.ready_file.chmod(0o600)
        self.start('readiness_file = "ready.json"\n' + self.config(
            [REFRESH], plex={"url": self.plex.url, "api_key_file": self.secret_file("plex.key", KEY)},
        ))

    def respond(self, request):
        if request.headers.get("x-plex-token") != KEY:
            return ProviderResponse(401, {"message": PRIVATE_TITLE})
        if request.query or request.body:
            return ProviderResponse(400, {})
        if (request.method, request.path) == ("GET", "/"):
            return ProviderResponse(200, {"MediaContainer": {"machineIdentifier": self.machine}})
        for rating_key, item in self.items.items():
            path = f"{ITEM}/{rating_key}"
            if (request.method, request.path) == ("GET", path):
                return ProviderResponse(200, {"MediaContainer": item})
            if (request.method, request.path) == ("PUT", path + "/refresh"):
                return self.refresh_response
        return ProviderResponse(404, {"message": PRIVATE_PATH})

    def assert_redacted(self, wire):
        for marker in (KEY, ACTION_TOKEN, MACHINE, PRIVATE_TITLE, PRIVATE_PATH,
                       MOVIE_GUID, EPISODE_GUID, SECTION_UUID, self.plex.url, str(self.home)):
            self.assertNotIn(marker, wire)

    def report(self, name, arguments, *, denied=False):
        result = self.call(name, arguments)
        self.assert_redacted(json.dumps(result))
        self.assertEqual(bool(result.get("isError")), denied, result)
        return result["structuredContent"]

    def approve(self, arguments):
        preview = self.report(REFRESH, arguments)
        self.assertEqual(preview["state"], "pending")
        self.assertEqual(preview["target_id"], arguments["target_id"])
        code, terminal = self.local("approve", preview["plan_id"])
        self.assertEqual(code, 0, terminal)
        self.assertIn(REFRESH, terminal)
        self.assert_redacted(terminal)
        owner, _ = json.JSONDecoder().raw_decode(terminal)
        self.assertEqual(owner["target_id"], preview["target_id"])
        self.assertEqual(owner["scope"], preview["scope"])
        return {"plan_id": preview["plan_id"]}

    def assert_writes(self, *expected_paths):
        writes = [r for r in self.plex.requests if r.method != "GET"]
        self.assertEqual([(r.method, r.path, r.query, r.body) for r in writes],
                         [("PUT", path, {}, b"") for path in expected_paths])
        for request in self.plex.requests:
            self.assertEqual(request.headers.get("x-plex-token"), KEY)
            self.assertEqual(request.headers.get("accept"), "application/json")
            self.assertNotIn("authorization", request.headers)
            self.assertNotIn("x-api-key", request.headers)

    def test_exact_leaf_refreshes_stay_accepted_without_completion_evidence(self):
        for args, item in ((MOVIE_ARGS, self.movie), (EPISODE_ARGS, self.episode)):
            with self.subTest(target=args["target_id"]):
                path = f"{ITEM}/{args['target_id']}"
                start = len(self.plex.requests)
                plan = self.approve(args)
                self.assertEqual([(r.method, r.path) for r in self.plex.requests[start:]],
                                 [("GET", "/"), ("GET", path)])
                submitted = self.report("action_execute", plan)
                self.assertEqual((submitted["state"], submitted["result"]),
                                 ("accepted", "plex_refresh_acknowledged"))
                self.assertIsNone(submitted.get("job_id"))
                item["updatedAt"] += 1
                self.assertEqual(self.report("action_verify", plan)["state"], "accepted")
                self.report("action_execute", plan, denied=True)
                self.assertEqual([(r.method, r.path) for r in self.plex.requests[start:]],
                                 [("GET", "/"), ("GET", path), ("GET", "/"), ("GET", path),
                                  ("PUT", path + "/refresh")])
        self.assert_writes(f"{ITEM}/42/refresh", f"{ITEM}/43/refresh")
        self.assert_redacted(self.journal.read_bytes().decode(errors="ignore"))

    def test_ambiguous_failed_submission_never_replays_or_falls_back_to_scan(self):
        plan = self.approve(MOVIE_ARGS)
        self.refresh_response = ProviderResponse(503, {"message": PRIVATE_TITLE})
        submitted = self.report("action_execute", plan)
        self.assertEqual((submitted["state"], submitted["result"]),
                         ("unknown", "plex_refresh_inconclusive"))
        network_calls = len(self.plex.requests)
        self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
        self.report("action_execute", plan, denied=True)
        self.assertEqual(len(self.plex.requests), network_calls)
        self.assert_writes(f"{ITEM}/42/refresh")

    def test_rechecks_server_guid_and_library_scope_before_dispatch(self):
        for item, field, altered in (
            (self.movie, "guid", "plex://movie/synthetic-other-movie"),
            (self.items[42], "librarySectionID", 9),
            (None, "machineIdentifier", "synthetic-private-other-machine"),
        ):
            with self.subTest(field=field):
                plan = self.approve(MOVIE_ARGS)
                if item is None:
                    old, self.machine = self.machine, altered
                else:
                    old, item[field] = item[field], altered
                try:
                    self.assertEqual(self.report("action_execute", plan)["state"], "stale")
                finally:
                    if item is None:
                        self.machine = old
                    else:
                        item[field] = old
        self.assert_writes()

    def test_rechecks_episode_coordinates_and_readiness_before_dispatch(self):
        plan = self.approve(EPISODE_ARGS)
        self.episode["parentRatingKey"] = "52"
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        plan = self.approve(MOVIE_ARGS)
        self.ready_file.unlink()
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        self.report(REFRESH, EPISODE_ARGS, denied=True)
        self.assert_writes()

    def test_rejects_nonleaf_ambiguous_and_misidentified_metadata(self):
        original = self.items[42]
        for item in (
            {"size": 2, "Metadata": [self.movie, self.movie.copy()]},
            {"Metadata": [{**self.movie, "ratingKey": "45"}]},
            {"Metadata": [{**self.movie, "key": f"{ITEM}/45"}]},
            {"Metadata": [{**self.movie, "librarySectionID": 6}]},
            {"Metadata": [{**self.movie, "type": "show"}]},
            {"Metadata": [{**self.movie, "guid": None}]},
        ):
            with self.subTest(item=item):
                self.items[42] = {**original, **item}
                self.report(REFRESH, MOVIE_ARGS, denied=True)
        self.assert_writes()

    def test_scope_and_provider_metadata_cannot_be_supplied_by_caller(self):
        for arguments in (
            {"target_id": "42,43"}, {"target_id": 0}, {"target_id": True},
            {**MOVIE_ARGS, "agent": PRIVATE_TITLE},
            {**MOVIE_ARGS, "path": PRIVATE_PATH},
            {**MOVIE_ARGS, "librarySectionID": 4},
        ):
            self.report(REFRESH, arguments, denied=True)
        instructions = {item["name"] for item in self.request("tools/list", {})["tools"]}
        for name in ("plex_scan_library", "plex_scan_section", "plex_scan_path"):
            self.assertNotIn(name, instructions)
            response = self.exchange("tools/call", {"name": name, "arguments": MOVIE_ARGS})
            self.assertIn("error", response)
            self.assert_redacted(json.dumps(response))
        self.assertEqual(self.plex.requests, [])


class MediaPlexScanAdvisory(ActionServer):
    def test_scans_have_no_provider_or_executable_plan(self):
        name = "plex_scan_library_path"
        self.start(f'allow = ["{name}"]\n')
        report = self.call(name, MOVIE_ARGS)["structuredContent"]
        self.assertIs(report["executable"], False)
        self.assertIs(report["target_verified"], False)
        self.assertNotIn("plan_id", report)
        invalid = self.call(name, {**MOVIE_ARGS, "path": PRIVATE_PATH})
        self.assertTrue(invalid["isError"])
        self.assertNotIn(PRIVATE_PATH, json.dumps(invalid))
        self.assertEqual({t["name"] for t in self.request("tools/list", {})["tools"]},
                         {name, "action_catalogue"})
