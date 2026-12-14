"""Exercise the five conditional provider operations and one-time delivery."""

from datetime import datetime, timedelta, timezone

import json
import sqlite3
import subprocess
import time

from action_support import ACTION_TOKEN
from actions_engine import ActionServer, ProviderResponse

CREATE = "wizarr_create_invitation"
REVOKE = "wizarr_revoke_invitation"
DOWNLOAD = "bazarr_download_subtitles"
DELETE = "media_delete_item"
REPLACE = "media_replace_release"
CONFIRM = "action_confirm_execute"
OPERATIONS = [CREATE, REVOKE, DOWNLOAD, DELETE, REPLACE]

INVITATIONS = "/api/invitations"
WIZARR_INVENTORY = [("GET", "/api/servers", {}), ("GET", "/api/libraries", {})]
MOVIES = "/api/providers/movies"
EPISODES = "/api/providers/episodes"
MOVIE_METADATA = "/api/movies"
EPISODE_METADATA = "/api/episodes"
SERIES_METADATA = "/api/series"
PROVIDER_STATUS = "/api/providers"
SEARCH_MOVIE = "bazarr_search_movie_subtitles"
SEARCH_EPISODE = "bazarr_search_episode_subtitles"
SUBTITLE_PAYLOAD = "synthetic-private-bazarr-serialized-choice"
SUBTITLE_URL = "https://synthetic-bazarr-choice.example.test/private"
SUBTITLE_PATH = "/synthetic-private/recovered-item.en.hi.srt"
SUBTITLE_PROVIDER = "synthetic_provider"
SUBTITLE_TITLE = "synthetic-private-bazarr-title"
MOVIE_ID = 71
SERIES_ID = 72
EPISODE_ID = 73
INVITATION_ORIGIN = "https://synthetic-invite.example.test"
INVITATION_CODE = "AB12CD34EF"
INVITATION_URL = f"{INVITATION_ORIGIN}/j/{INVITATION_CODE}"
PROVIDER_KEYS = {
    "wizarr": "synthetic-wizarr-key",
    "bazarr": "synthetic-bazarr-key",
    "recovery": "synthetic-guarded-recovery-key",
}
REVISION = "ab" * 32
CHANGED_REVISION = "cd" * 32
PRIVATE = "/synthetic-private/recovered-item.mkv"

CREATE_SELECTION = {"target_id": 12, "library_id": 34}
CREATE_BODY = {
    "server_ids": [12],
    "library_ids": [34],
    "expires_in_days": 1,
    "unlimited": False,
    "allow_downloads": False,
    "allow_live_tv": False,
    "allow_mobile_uploads": False,
}
REVOKE_SELECTION = {"target_id": 56}
REVOKE_PATH = f"{INVITATIONS}/56"
DELETE_SELECTION = {"target_id": 42}
REPLACE_SELECTION = {"target_id": 42, "release_id": 8}


class MediaActionRestricted(ActionServer):
    def setUp(self):
        super().setUp()
        self.revision = REVISION
        self.link_verified = True
        self.metadata_verified = True
        self.remove_record = False
        self.recovery_candidates = {
            "candidates": [
                {"release_id": 8, "label": "Synthetic 1080p", "path": PRIVATE},
                {"release_id": 9, "label": PRIVATE},
                {"release_id": 10, "label": f"Hash:{REVISION}"},
                {"release_id": 11, "label": PROVIDER_KEYS["recovery"]},
                {"release_id": 8, "label": "Duplicate"},
                {"release_id": -1, "label": "Invalid ID"},
                {"release_id": 2147483648, "label": "Out of range"},
                *({"release_id": i, "label": f"Candidate {i}"} for i in range(20, 32)),
            ],
            "availability_verified": False,
        }
        self.recovery_preview = {}
        self.recovery_receipt = {}
        self.override = {}
        self.bazarr_media_path = PRIVATE
        self.bazarr_subtitles = []
        self.bazarr_download_missing_readback = False
        self.wizarr_server = {
            "id": 12, "name": "Synthetic Plex", "server_type": "plex", "verified": True,
            "server_url": "https://synthetic-private-plex.example.test",
        }
        self.wizarr_library = {
            "id": 34, "name": "Synthetic Library", "external_id": "567", "server_id": 12,
            "server_name": self.wizarr_server["name"], "enabled": True,
        }
        self.wizarr_invitation = None
        self.wizarr_create_response = None
        self.wizarr_missing_readback = False
        self.wizarr_drift_after_create = False
        self.providers = {}
        self.settings = {}
        for name, key in PROVIDER_KEYS.items():
            provider = self.mock_provider(lambda request, name=name: self.respond(name, request))
            self.providers[name] = provider
            self.settings[name] = {
                "url": provider.url, "api_key_file": self.secret_file(f"{name}.key", key),
            }
        self.settings["wizarr"]["invitation_origin"] = INVITATION_ORIGIN
        self.ready_file = self.home / "ready.json"
        self.ready_file.write_text(json.dumps({
            "observed_at": int(time.time()), "playback_idle": True,
            "storage_healthy": True, "maintenance_clear": True,
        }), encoding="utf-8")
        self.ready_file.chmod(0o600)

    def actions_config(self, settings=None):
        return (
            'approval = "chatgpt"\nreadiness_file = "ready.json"\n'
            f"execute_l3 = {json.dumps(OPERATIONS)}\n"
            + self.config(OPERATIONS + [SEARCH_MOVIE, SEARCH_EPISODE], **(settings if settings is not None else self.settings))
        )

    def respond(self, service, request):
        if request.headers.get("x-api-key") != PROVIDER_KEYS[service]:
            return ProviderResponse(401, {"message": PRIVATE})
        if service == "bazarr":
            return self.respond_bazarr(request)
        if service == "wizarr":
            return self.respond_wizarr(request)
        if request.method != "POST" or request.query:
            return ProviderResponse(404, {"message": PRIVATE})
        data = request.json()
        path = request.path
        if service == "recovery":
            if path == "/v3/candidates" and data == {"media_type": "movie", "id": 111}:
                return ProviderResponse(200, self.recovery_candidates)
            for route, expected in (
                ("/v2/delete", {"id": 42}),
                ("/v2/replace", {"id": 42, "release_id": 8}),
                ("/v3/delete", {"media_type": "episode", "id": 111}),
                ("/v3/replace", {"media_type": "movie", "id": 111, "release_id": 8}),
            ):
                evidence = {
                    "id": expected["id"], "arr_id": 111, "file_id": 222,
                    "media_type": expected.get("media_type", "movie"),
                    "size": 3333, "link_verified": self.link_verified,
                    "metadata_verified": self.metadata_verified,
                    "replacement_link_verified": "release_id" in expected,
                    "remove_record": self.remove_record,
                    "release_id": expected.get("release_id"), "revision": self.revision,
                    "path": PRIVATE,
                }
                if path == f"{route}/preview" and data == expected:
                    return ProviderResponse(200, {**evidence, **self.recovery_preview})
                if path == route and data == {**expected, "revision": self.revision}:
                    return self.override.get(route) or ProviderResponse(200, {
                        **evidence, "status": "completed", **self.recovery_receipt,
                    })
        return ProviderResponse(404, {"message": PRIVATE})

    def respond_wizarr(self, request):
        if request.query:
            return ProviderResponse(404, {"message": PRIVATE})

        if request.method == "GET" and not request.body:
            resources = {
                "/api/servers": ("servers", [self.wizarr_server]),
                "/api/libraries": ("libraries", [self.wizarr_library]),
                INVITATIONS: ("invitations", (
                    [self.wizarr_invitation]
                    if self.wizarr_invitation and not self.wizarr_missing_readback else []
                )),
            }
            if request.path in resources:
                name, rows = resources[request.path]
                return ProviderResponse(200, {"count": len(rows), name: rows})

        if request.method == "POST" and request.path == INVITATIONS and request.json() == CREATE_BODY:
            created = datetime.now(timezone.utc).replace(tzinfo=None)
            invitation = {
                "id": 56,
                "code": INVITATION_CODE,
                "url": f"/j/{INVITATION_CODE}",
                "expires": (created + timedelta(days=1)).isoformat(),
                "duration": "unlimited",
                "unlimited": False,
                "server_names": [self.wizarr_server["name"]],
            }
            self.wizarr_invitation = {
                **invitation,
                "created": created.isoformat(),
                "status": "pending",
                "used_at": None,
                "used_by": None,
                "specific_libraries": [],
            }
            if self.wizarr_drift_after_create:
                self.wizarr_library["external_id"] = "568"
            return self.wizarr_create_response or ProviderResponse(201, {"invitation": invitation})

        if request.method == "DELETE" and request.path == REVOKE_PATH and not request.body:
            self.wizarr_invitation = None
            return ProviderResponse(200, {})
        return ProviderResponse(404, {"message": PRIVATE})

    def respond_bazarr(self, request):
        if request.method == "GET" and not request.body:
            if request.path == SERIES_METADATA and request.query == {"seriesid[]": [str(SERIES_ID)]}:
                return ProviderResponse(200, {"data": [{
                    "sonarrSeriesId": SERIES_ID, "tvdbId": 63, "profileId": 2,
                }]})
            if request.path == PROVIDER_STATUS and not request.query:
                return ProviderResponse(200, {"data": [{
                    "name": SUBTITLE_PROVIDER, "status": "Good", "retry": "-",
                }]})
        for path, metadata, target, target_id in (
            (MOVIES, MOVIE_METADATA, "radarrid", MOVIE_ID),
            (EPISODES, EPISODE_METADATA, "episodeid", EPISODE_ID),
        ):
            if request.method == "GET" and not request.body:
                if request.path == metadata and request.query == {f"{target}[]": [str(target_id)]}:
                    identity = {
                        "radarrId": target_id, "profileId": 2, "imdbId": "tt0111161", "year": 2021,
                    } if path == MOVIES else {
                        "sonarrSeriesId": SERIES_ID, "sonarrEpisodeId": target_id,
                        "season": 1, "episode": 2,
                    }
                    return ProviderResponse(200, {"data": [{
                        **identity, "path": self.bazarr_media_path, "title": SUBTITLE_TITLE,
                        "subtitles": self.bazarr_subtitles,
                        "missing_subtitles": [{"code2": "en", "hi": True, "forced": False}],
                    }]})
                if request.path == path and request.query == {target: [str(target_id)]}:
                    return ProviderResponse(200, {"data": [{
                        "provider": SUBTITLE_PROVIDER, "subtitle": SUBTITLE_PAYLOAD,
                        "language": "en", "forced": "False", "hearing_impaired": "True",
                        "original_format": "False", "url": SUBTITLE_URL,
                    }]})
            if request.method == "POST" and request.path == path and not request.query:
                if request.json() == self.bazarr_post_body(target, target_id):
                    if not self.bazarr_download_missing_readback:
                        self.bazarr_subtitles = [self.bazarr_destination()]
                    return ProviderResponse(204, None)
        return ProviderResponse(404, {"message": PRIVATE})

    @staticmethod
    def bazarr_post_body(target, target_id):
        body = {
            target: target_id, "hi": "True", "forced": "False", "original_format": "False",
            "provider": SUBTITLE_PROVIDER, "subtitle": SUBTITLE_PAYLOAD,
        }
        if target == "episodeid":
            body["seriesid"] = SERIES_ID
        return body

    @staticmethod
    def bazarr_destination():
        return {"code2": "en", "code3": "eng", "hi": True, "forced": False, "path": SUBTITLE_PATH}

    def assert_private(self, wire, *, delivered=False):
        for marker in (
            ACTION_TOKEN, *PROVIDER_KEYS.values(), REVISION, CHANGED_REVISION, PRIVATE,
            SUBTITLE_PAYLOAD, SUBTITLE_URL, SUBTITLE_PATH, SUBTITLE_TITLE,
            self.wizarr_server["server_url"],
            *(provider.url for provider in self.providers.values()),
        ):
            self.assertNotIn(marker, wire)
        if not delivered:
            for marker in (INVITATION_ORIGIN, INVITATION_CODE):
                self.assertNotIn(marker, wire)

    def report(self, name, args, *, denied=False, delivered=False):
        response = self.call(name, args)
        self.assert_private(json.dumps(response), delivered=delivered)
        self.assertEqual(bool(response.get("isError")), denied, response)
        return response["structuredContent"]

    def plan(self, action, args):
        pending = self.report(action, args)
        self.assertEqual(pending["state"], "pending")
        self.assertEqual(pending["risk"], "L3")
        return {"plan_id": pending["plan_id"], "review": pending["review"]}

    def assert_requests(self, service, expected):
        self.assertEqual([
            (r.method, r.path, r.json() if r.body else r.query)
            for r in self.providers[service].requests
        ], expected)

    def assert_journal_private(self):
        paths = list(self.state.glob("actions.sqlite3*"))
        self.assertIn(self.journal, paths)
        for path in paths:
            self.assert_private(path.read_bytes().decode(errors="ignore"))

    def test_exact_invitation_creation_delivery_and_unused_revocation(self):
        self.start(self.actions_config())
        create = self.plan(CREATE, CREATE_SELECTION)
        self.assertEqual(create["review"]["scope"], {
            "server_id": 12, "library_id": 34, "single_use": True, "redemption_hours": 24,
            "admin": False, "saved_library_scope": "unverified",
        })
        self.assert_requests("wizarr", WIZARR_INVENTORY)
        confirmed = self.report(CONFIRM, create, delivered=True)
        self.assertEqual(confirmed["state"], "verified")
        self.assertEqual(confirmed["delivery"]["invitation_url"], INVITATION_URL)
        self.assertEqual(confirmed["delivery"]["saved_library_scope"], "unverified")
        self.assertLessEqual(abs(confirmed["delivery"]["expires_at"] - int(time.time()) - 86400), 5)
        for tool in ("action_status", "action_verify", "action_follow_up"):
            response = self.report(tool, {"plan_id": create["plan_id"]})
            self.assertNotIn("delivery", response)
        self.report(CONFIRM, create, denied=True)
        self.assert_journal_private()
        self.assert_private(self.stop())
        self.start(self.actions_config())
        self.assertEqual(self.report("action_status", {"plan_id": create["plan_id"]})["state"], "verified")
        self.report(CONFIRM, create, denied=True)
        revoke = self.plan(REVOKE, REVOKE_SELECTION)
        self.assertEqual(revoke["review"]["scope"], {
            "invitation_id": 56, "unused_only": True,
        })
        self.assertEqual(self.report(CONFIRM, revoke)["state"], "verified")
        self.report(CONFIRM, revoke, denied=True)
        self.assert_requests("wizarr", WIZARR_INVENTORY * 2 + [
            ("POST", INVITATIONS, CREATE_BODY),
            ("GET", INVITATIONS, {}),
        ] + WIZARR_INVENTORY + [
            ("GET", INVITATIONS, {}),
            ("GET", INVITATIONS, {}),
            ("DELETE", REVOKE_PATH, {}),
            ("GET", INVITATIONS, {}),
        ])
        self.assert_journal_private()

    def search_subtitles(self, tool, target_id):
        search = self.report(tool, {"target_id": target_id})
        self.assertEqual((search["state"], search["risk"]), ("pending", "L2"))
        result = self.report(CONFIRM, {"plan_id": search["plan_id"], "review": search["review"]})
        self.assertEqual((result["state"], result["result"]), (
            "verified", "subtitle_search_candidates_found",
        ))
        candidates = result["delivery"]["candidates"]
        self.assertEqual(len(candidates), 1)
        self.assertIsInstance(candidates[0]["candidate_id"], int)
        self.assertGreater(candidates[0]["candidate_id"], 0)
        for status_tool in ("action_status", "action_verify", "action_follow_up"):
            response = self.report(status_tool, {"plan_id": search["plan_id"]})
            self.assertNotIn("delivery", response)
        return candidates[0]["candidate_id"]

    def test_movie_download_pins_exact_candidate(self):
        self.check_download("movie", SEARCH_MOVIE, MOVIES, MOVIE_METADATA, "radarrid", MOVIE_ID)

    def test_episode_download_pins_exact_candidate(self):
        self.check_download("episode", SEARCH_EPISODE, EPISODES, EPISODE_METADATA, "episodeid", EPISODE_ID)

    def check_download(self, kind, search_tool, path, metadata, target, target_id):
        self.start(self.actions_config())
        commands = []
        self.bazarr_subtitles = []
        reads = [("GET", metadata, {f"{target}[]": [str(target_id)]})]
        if kind == "episode":
            reads.append(("GET", SERIES_METADATA, {"seriesid[]": [str(SERIES_ID)]}))
        preflight = reads + [("GET", PROVIDER_STATUS, {})]
        candidate_id = self.search_subtitles(search_tool, target_id)
        commands.extend(preflight * 2 + [("GET", path, {target: [str(target_id)]})])
        self.assert_requests("bazarr", commands)

        plan = self.plan(DOWNLOAD, {
            "target_id": target_id, "media_type": kind, "candidate_id": candidate_id,
        })
        scope = plan["review"]["scope"]
        self.assertEqual(scope["candidate_id"], candidate_id)
        self.assertEqual(scope["language"], "en")
        self.assertEqual(scope["media_type"], kind)
        self.assertIs(scope["forced"], False)
        self.assertIs(scope["hearing_impaired"], True)
        commands.extend(preflight)
        self.assert_requests("bazarr", commands)

        accepted = self.report(CONFIRM, plan)
        self.assertEqual((accepted["state"], accepted["result"]), (
            "accepted", "subtitle_download_accepted",
        ))
        self.report(CONFIRM, plan, denied=True)
        commands.extend(preflight + [("POST", path, self.bazarr_post_body(target, target_id))])
        self.assert_requests("bazarr", commands)

        verified = self.report("action_verify", {"plan_id": plan["plan_id"]})
        self.assertEqual((verified["state"], verified["result"]), (
            "verified", "matching_subtitle_indexed",
        ))
        commands.extend(reads)
        self.assert_requests("bazarr", commands)

        self.assert_journal_private()
        self.assert_private(self.stop())
        self.start(self.actions_config())
        self.report(CONFIRM, plan, denied=True)
        self.assert_requests("bazarr", commands)

    def test_download_blocks_stale_target(self):
        self.check_conflict("target_path")

    def test_download_blocks_existing_destination(self):
        self.check_conflict("existing_destination")

    def check_conflict(self, conflict):
        self.start(self.actions_config())
        self.bazarr_media_path = PRIVATE
        self.bazarr_subtitles = []
        selection = {
            "target_id": MOVIE_ID, "media_type": "movie",
            "candidate_id": self.search_subtitles(SEARCH_MOVIE, MOVIE_ID),
        }
        plan = self.plan(DOWNLOAD, selection)
        if conflict == "target_path":
            self.bazarr_media_path += ".changed"
        else:
            self.bazarr_subtitles = [self.bazarr_destination()]
        self.assertEqual(self.report(CONFIRM, plan)["state"], "stale")
        self.report(CONFIRM, plan, denied=True)
        self.report(DOWNLOAD, selection, denied=True)
        self.assertEqual([
            request.method for request in self.providers["bazarr"].requests
            if request.method != "GET"
        ], [])
        self.assert_journal_private()

    def test_subtitle_download_does_not_retry_without_matching_readback(self):
        self.start(self.actions_config())
        self.bazarr_download_missing_readback = True
        plan = self.plan(DOWNLOAD, {
            "target_id": MOVIE_ID, "media_type": "movie",
            "candidate_id": self.search_subtitles(SEARCH_MOVIE, MOVIE_ID),
        })
        self.assertEqual(self.report(CONFIRM, plan)["state"], "accepted")
        verified = self.report("action_verify", {"plan_id": plan["plan_id"]})
        self.assertNotEqual(verified["state"], "verified")
        self.report(CONFIRM, plan, denied=True)
        posts = [request for request in self.providers["bazarr"].requests if request.method == "POST"]
        self.assertEqual([(request.path, request.query, request.json()) for request in posts], [
            (MOVIES, {}, self.bazarr_post_body("radarrid", MOVIE_ID)),
        ])
        self.assert_journal_private()

    def test_exact_recovery_commands_and_stale_or_replayed_review(self):
        self.start(self.actions_config())
        commands = []
        for operation, args, path, body in (
            (DELETE, DELETE_SELECTION, "/v2/delete", {"id": 42}),
            (REPLACE, REPLACE_SELECTION, "/v2/replace", {"id": 42, "release_id": 8}),
        ):
            with self.subTest(operation=operation):
                plan = self.plan(operation, args)
                self.assertEqual(plan["review"]["scope"], {
                    "media_type": "movie", "arr_id": 111, "file_id": 222, "size_bytes": 3333,
                    "link_verified": True, "metadata_verified": True,
                    "remove_record": False, "link_restore_requires_torrent": True,
                    "replacement_link_verified": operation == REPLACE,
                    "release_id": body.get("release_id"),
                })
                commands.append(("POST", f"{path}/preview", body))
                wrong_target = {**plan, "review": {**plan["review"], "target_id": 43}}
                self.report(CONFIRM, wrong_target, denied=True)
                self.assert_requests("recovery", commands)
                self.assertEqual(self.report(CONFIRM, plan)["state"], "verified")
                self.report(CONFIRM, plan, denied=True)
                commands.extend([
                    ("POST", f"{path}/preview", body),
                    ("POST", path, {**body, "revision": REVISION}),
                ])
                self.assert_requests("recovery", commands)
        plan = self.plan(REPLACE, REPLACE_SELECTION)
        self.revision = CHANGED_REVISION
        self.assertEqual(self.report(CONFIRM, plan)["state"], "stale")
        self.report(CONFIRM, plan, denied=True)
        self.assert_requests("recovery", commands + [
            ("POST", "/v2/replace/preview", {"id": 42, "release_id": 8}),
        ] * 2)
        self.assert_journal_private()

    def automatic_config(self):
        return self.actions_config({
            **self.settings,
            "recovery": {**self.settings["recovery"], "automatic_links": True},
        })

    def test_automatic_recovery_discovers_sanitized_candidates_without_a_plan(self):
        self.start(self.automatic_config())
        args = {"target_id": 111, "media_type": "movie"}
        result = self.report(REPLACE, args)
        self.assertEqual(result, {
            "candidates": [
                {"release_id": 8, "label": "Synthetic 1080p"},
                *({"release_id": i, "label": f"Candidate {i}"} for i in range(20, 29)),
            ],
            "availability_verified": False,
        })
        with sqlite3.connect(self.journal) as journal:
            self.assertEqual(journal.execute("SELECT COUNT(*) FROM plans").fetchone(), (0,))
        self.report(REPLACE, {**args, "release_id": 0}, denied=True)
        self.report(REPLACE, {**args, "media_type": "series"}, denied=True)
        self.report(REPLACE, REPLACE_SELECTION, denied=True)
        self.report(DELETE, DELETE_SELECTION, denied=True)
        self.assert_requests("recovery", [("POST", "/v3/candidates", {"media_type": "movie", "id": 111})])

    def test_automatic_reviews_bind_mode_kind_target_and_release(self):
        self.start(self.automatic_config())
        commands = []
        for operation, media_type, release, route in (
            (DELETE, "episode", {}, "/v3/delete"),
            (REPLACE, "movie", {"release_id": 8}, "/v3/replace"),
        ):
            with self.subTest(operation=operation):
                args = {"target_id": 111, "media_type": media_type, **release}
                expected = {"id": 111, "media_type": media_type, **release}
                plan = self.plan(operation, args)
                scope = plan["review"]["scope"]
                self.assertEqual(plan["review"]["target_id"], 111)
                self.assertEqual(scope["arr_id"], 111)
                self.assertTrue(scope["automatic_links"])
                self.assertTrue(scope["arr_metadata_verified"])
                self.assertEqual(scope["replacement_candidate_verified"], bool(release))
                self.assertNotIn("metadata_verified", scope)
                self.assertNotIn("replacement_link_verified", scope)
                self.assertEqual(scope["media_type"], media_type)
                self.assertEqual(scope["release_id"], release.get("release_id"))
                commands.append(("POST", f"{route}/preview", expected))
                for changed in (
                    {"automatic_links": False}, {"media_type": "series"},
                    {"arr_id": 112}, {"release_id": 9},
                ):
                    review = {**plan["review"], "scope": {**scope, **changed}}
                    self.report(CONFIRM, {**plan, "review": review}, denied=True)
                self.assert_requests("recovery", commands)
                self.assertEqual(self.report(CONFIRM, plan)["state"], "verified")
                self.report(CONFIRM, plan, denied=True)
                commands.extend([
                    ("POST", f"{route}/preview", expected),
                    ("POST", route, {**expected, "revision": REVISION}),
                ])
                self.assert_requests("recovery", commands)
        args = {"target_id": 111, "media_type": "movie", "release_id": 8}
        plan = self.plan(REPLACE, args)
        self.recovery_preview["arr_id"] = 112
        self.assertEqual(self.report(CONFIRM, plan)["state"], "stale")
        self.assert_requests("recovery", commands + [
            ("POST", "/v3/replace/preview", {"id": 111, "media_type": "movie", "release_id": 8}),
        ] * 2)
        self.assert_journal_private()

    def test_enrolled_plan_cannot_dispatch_after_switching_recovery_modes(self):
        self.start(self.actions_config())
        plan = self.plan(REPLACE, REPLACE_SELECTION)
        self.start(self.automatic_config())
        self.report(CONFIRM, plan, denied=True)
        self.assert_requests("recovery", [
            ("POST", "/v2/replace/preview", {"id": 42, "release_id": 8}),
        ])

    def test_missing_link_or_saved_metadata_fails_closed(self):
        self.start(self.actions_config())
        delete = self.plan(DELETE, DELETE_SELECTION)
        self.link_verified = False
        self.assertEqual(self.report(CONFIRM, delete)["state"], "stale")
        self.report(DELETE, DELETE_SELECTION, denied=True)
        self.link_verified = True
        self.metadata_verified = False
        self.report(REPLACE, REPLACE_SELECTION, denied=True)
        self.assert_requests("recovery", [
            ("POST", "/v2/delete/preview", {"id": 42}),
        ] * 3 + [("POST", "/v2/replace/preview", {"id": 42, "release_id": 8})])

    def test_record_removal_is_rejected_by_schema_and_helper_evidence(self):
        self.start(self.actions_config())
        for flag in (False, True):
            self.report(DELETE, {**DELETE_SELECTION, "remove_record": flag}, denied=True)
        self.assert_requests("recovery", [])
        self.remove_record = True
        self.report(DELETE, DELETE_SELECTION, denied=True)
        self.assert_requests("recovery", [("POST", "/v2/delete/preview", {"id": 42})])

    def test_exact_recovery_evidence_requires_a_verified_replacement_link(self):
        self.start(self.actions_config())
        replace_body = {"id": 42, "release_id": 8}
        for value in (None, False):
            self.recovery_preview["replacement_link_verified"] = value
            self.report(REPLACE, REPLACE_SELECTION, denied=True)
        self.recovery_preview["replacement_link_verified"] = True
        self.report(DELETE, DELETE_SELECTION, denied=True)
        self.recovery_preview.clear()
        plan = self.plan(REPLACE, REPLACE_SELECTION)
        self.recovery_receipt["replacement_link_verified"] = False
        self.assertEqual(self.report(CONFIRM, plan)["state"], "unknown")
        self.report(CONFIRM, plan, denied=True)
        replace_preview = ("POST", "/v2/replace/preview", replace_body)
        self.assert_requests("recovery", [
            replace_preview, replace_preview, ("POST", "/v2/delete/preview", {"id": 42}),
            replace_preview, replace_preview,
            ("POST", "/v2/replace", {**replace_body, "revision": REVISION}),
        ])

    def test_legacy_recovery_journal_rows_are_readable_but_cannot_dispatch(self):
        self.start(self.actions_config())
        delete = self.plan(DELETE, DELETE_SELECTION)
        replace = self.plan(REPLACE, REPLACE_SELECTION)
        with sqlite3.connect(self.journal) as journal:
            journal.execute(
                "UPDATE plans SET scope = '[1,111,222,3333]', param = 1 WHERE id = ?",
                (delete["plan_id"],),
            )
            journal.execute(
                "UPDATE plans SET scope = '[1,111,222,3333]' WHERE id = ?",
                (replace["plan_id"],),
            )
        for plan, remove_record in ((delete, True), (replace, False)):
            args = {"plan_id": plan["plan_id"]}
            status = self.report("action_status", args)
            self.assertEqual(status["state"], "pending")
            self.assertNotIn("review", status)
            self.assertEqual(status["scope"]["remove_record"], remove_record)
            self.assertTrue(status["scope"]["legacy_protocol"])
            self.assertNotIn("link_verified", status["scope"])
            follow_up = self.report("action_follow_up", args)
            self.assertEqual(follow_up["owner_step"], "reassess")
            self.report(CONFIRM, plan, denied=True)
            with sqlite3.connect(self.journal) as journal:
                journal.execute("UPDATE plans SET state = 'unknown' WHERE id = ?", (plan["plan_id"],))
            self.assertEqual(self.report("action_verify", args)["state"], "unknown")
            self.assertEqual(self.report("action_follow_up", args)["owner_step"], "reconcile")
        self.assert_requests("recovery", [
            ("POST", "/v2/delete/preview", {"id": 42}),
            ("POST", "/v2/replace/preview", {"id": 42, "release_id": 8}),
        ])

    def test_invalid_invitation_receipt_never_delivers_or_retries(self):
        self.start(self.actions_config())
        plan = self.plan(CREATE, CREATE_SELECTION)
        expires = (datetime.now(timezone.utc).replace(tzinfo=None) + timedelta(days=1)).isoformat()
        self.wizarr_create_response = ProviderResponse(201, {"invitation": {
            "id": 56, "code": INVITATION_CODE, "expires": expires, "duration": "unlimited",
            "unlimited": False, "server_names": [self.wizarr_server["name"]],
            "url": f"https://unexpected.example.test/j/{INVITATION_CODE}",
        }})
        self.assertEqual(self.report(CONFIRM, plan)["state"], "unknown")
        self.assertEqual(self.report("action_verify", {"plan_id": plan["plan_id"]})["state"], "unknown")
        self.report(CONFIRM, plan, denied=True)
        self.assert_requests("wizarr", WIZARR_INVENTORY * 2 + [("POST", INVITATIONS, CREATE_BODY)])
        self.assert_journal_private()

    def test_stale_wizarr_server_identity_prevents_creation(self):
        self.start(self.actions_config())
        plan = self.plan(CREATE, CREATE_SELECTION)
        self.wizarr_server["server_url"] += "/changed"
        self.assertEqual(self.report(CONFIRM, plan)["state"], "stale")
        self.report(CONFIRM, plan, denied=True)
        self.assert_requests("wizarr", WIZARR_INVENTORY * 2)

    def test_stale_wizarr_library_identity_prevents_creation(self):
        self.start(self.actions_config())
        plan = self.plan(CREATE, CREATE_SELECTION)
        self.wizarr_library["external_id"] = "568"
        self.assertEqual(self.report(CONFIRM, plan)["state"], "stale")
        self.report(CONFIRM, plan, denied=True)
        self.assert_requests("wizarr", WIZARR_INVENTORY * 2)

    def test_post_create_library_drift_withholds_delivery(self):
        self.start(self.actions_config())
        plan = self.plan(CREATE, CREATE_SELECTION)
        self.wizarr_drift_after_create = True
        confirmed = self.report(CONFIRM, plan)
        self.assertEqual(confirmed["state"], "unknown")
        self.assertNotIn("delivery", confirmed)
        self.report(CONFIRM, plan, denied=True)
        self.assert_requests("wizarr", WIZARR_INVENTORY * 2 + [
            ("POST", INVITATIONS, CREATE_BODY),
            ("GET", INVITATIONS, {}),
        ] + WIZARR_INVENTORY)
        self.assert_journal_private()

    def test_missing_invitation_readback_withholds_delivery_and_prevents_replay(self):
        self.start(self.actions_config())
        plan = self.plan(CREATE, CREATE_SELECTION)
        self.wizarr_missing_readback = True
        confirmed = self.report(CONFIRM, plan)
        self.assertEqual(confirmed["state"], "unknown")
        self.assertNotIn("delivery", confirmed)
        self.report(CONFIRM, plan, denied=True)
        self.assert_requests("wizarr", WIZARR_INVENTORY * 2 + [
            ("POST", INVITATIONS, CREATE_BODY),
            ("GET", INVITATIONS, {}),
        ])
        self.assert_journal_private()

    def test_invitation_used_after_preview_cannot_be_revoked(self):
        self.start(self.actions_config())
        create = self.plan(CREATE, CREATE_SELECTION)
        self.assertEqual(self.report(CONFIRM, create, delivered=True)["state"], "verified")
        revoke = self.plan(REVOKE, REVOKE_SELECTION)
        self.wizarr_invitation.update(
            status="used",
            used_at=self.wizarr_invitation["created"],
            used_by="synthetic-user",
        )
        self.assertEqual(self.report(CONFIRM, revoke)["state"], "stale")
        self.report(CONFIRM, revoke, denied=True)
        self.report(REVOKE, REVOKE_SELECTION, denied=True)
        self.assert_requests("wizarr", WIZARR_INVENTORY * 2 + [
            ("POST", INVITATIONS, CREATE_BODY),
            ("GET", INVITATIONS, {}),
        ] + WIZARR_INVENTORY + [("GET", INVITATIONS, {})] * 3)
        self.assert_journal_private()

    def test_invitation_origin_requires_bare_https(self):
        for origin in (None, "http://synthetic-invite.example.test", f"{INVITATION_ORIGIN}/subpath"):
            with self.subTest(origin=origin):
                settings = {name: fields.copy() for name, fields in self.settings.items()}
                del settings["wizarr"]["invitation_origin"]
                if origin is not None:
                    settings["wizarr"]["invitation_origin"] = origin
                result = subprocess.run(
                    [self.binary, "--actions"], env=self.environment(self.actions_config(settings)),
                    cwd=self.home, stdin=subprocess.DEVNULL, capture_output=True, timeout=10,
                )
                self.assertNotEqual(result.returncode, 0)
                diagnostic = b"HTTPS origin" if origin and origin.startswith("https://") else b"HTTPS invitation origin"
                self.assertIn(diagnostic, result.stderr)
                if origin:
                    self.assertNotIn(origin.encode(), result.stderr)
        self.assert_requests("wizarr", [])
