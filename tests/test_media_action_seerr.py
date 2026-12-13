"""Verify exact Seerr creation and whole-request decisions with synthetic actors."""

import json
import time

from action_support import ACTION_TOKEN
from actions_engine import ActionServer, ProviderResponse

REQUEST_MOVIE = "seerr_request_movie"
REQUEST_SEASON = "seerr_request_season"
APPROVE = "seerr_approve_request"
DECLINE = "seerr_decline_request"
MOVIE_ARGS = {"target_id": 401}
SEASON_ARGS = {"target_id": 402, "season": 2}
APPROVE_ARGS = {"target_id": 91}
DECLINE_ARGS = {"target_id": 92}
API = "/api/v1"
AUTH = API + "/auth/me"
QUOTA = API + "/user/2/quota"
REQUEST = API + "/request"
KEY = "synthetic-seerr-write-key_18"
PRIVATE_TITLE = "synthetic-private-seerr-title_18"
PRIVATE_USER = "synthetic-private-requester_18"
PRIVATE_EMAIL = "private-seerr-fixture@example.invalid"
PRIVATE_ROOT = "/synthetic-private-seerr-root"


def request_item(identifier, tmdb, media_type, seasons=(), *, requester=2, is_4k=False):
    return {
        "id": identifier, "status": 1, "type": media_type, "is4k": is_4k,
        "media": {"id": 700 + identifier, "tmdbId": tmdb, "mediaType": media_type,
                  "title": PRIVATE_TITLE},
        "requestedBy": {"id": requester, "displayName": PRIVATE_USER, "email": PRIVATE_EMAIL},
        "ignoreQuota": False, "isAutoRequest": False,
        "updatedAt": "2026-01-02T03:04:05.000Z",
        "seasons": [{"seasonNumber": n, "status": 1} for n in seasons],
    }


class MediaActionSeerr(ActionServer):
    def setUp(self):
        super().setUp()
        self.actors = {
            "1": {"id": 1, "permissions": 2, "email": PRIVATE_EMAIL},
            "2": {"id": 2, "permissions": 32, "displayName": PRIVATE_USER},
        }
        self.quota = {
            media: {"limit": 5, "used": 0, "remaining": 5, "restricted": False}
            for media in ("movie", "tv")
        }
        self.catalog = {
            ("movie", 401): {"id": 401, "title": PRIVATE_TITLE},
            ("tv", 402): {
                "id": 402, "name": PRIVATE_TITLE,
                "seasons": [{"id": 555 + season, "seasonNumber": season, "episodeCount": 8}
                            for season in (1, 2, 3)],
            },
        }
        self.records = {
            91: request_item(91, 501, "tv", (3, 2), requester=23, is_4k=True),
            92: request_item(92, 502, "movie", requester=24),
        }
        self.creation_ack = {}
        self.approval_status = {}
        self.readback_unavailable = set()
        self.seerr = self.mock_provider(self.respond)
        self.ready_file = self.home / "ready.json"
        self.ready_file.write_text(json.dumps({
            "observed_at": int(time.time()), "playback_idle": True,
            "storage_healthy": True, "maintenance_clear": True,
        }), encoding="utf-8")
        self.ready_file.chmod(0o600)
        self.start('readiness_file = "ready.json"\n' + self.config(
            [REQUEST_MOVIE, REQUEST_SEASON, APPROVE, DECLINE],
            seerr={"url": self.seerr.url, "requester_id": 2,
                   "api_key_file": self.secret_file("seerr.key", KEY)},
        ))

    def respond(self, request):
        actor = request.headers.get("x-api-user")
        if request.headers.get("x-api-key") != KEY or actor not in self.actors:
            return ProviderResponse(401, {"message": PRIVATE_EMAIL})
        if request.query:
            return ProviderResponse(400, {})
        path = request.path
        if request.method == "GET":
            if path == AUTH:
                return ProviderResponse(200, self.actors[actor])
            if path == QUOTA and actor == "2":
                return ProviderResponse(200, self.quota)
            for (media, tmdb), value in self.catalog.items():
                if path == f"{API}/{media}/{tmdb}" and actor == "2":
                    return ProviderResponse(200, value)
            for identifier, record in self.records.items():
                if path == f"{REQUEST}/{identifier}":
                    if record["status"] != 1 and identifier in self.readback_unavailable:
                        return ProviderResponse(503, {"message": PRIVATE_EMAIL})
                    return ProviderResponse(200, record)
        if request.method == "POST" and path == REQUEST and actor == "2":
            body = request.json()
            media, tmdb = body["mediaType"], body["mediaId"]
            identifier = 100 + len(self.records)
            created = request_item(identifier, tmdb, media, body.get("seasons", []))
            self.records[identifier] = created
            self.catalog[(media, tmdb)]["mediaInfo"] = {
                **created["media"], "status": 2, "requests": [created],
                "seasons": created["seasons"],
            }
            return ProviderResponse(201, {**created, **self.creation_ack})
        if request.method == "POST" and actor == "1":
            for identifier, record in self.records.items():
                decisions = {f"{REQUEST}/{identifier}/approve": self.approval_status.get(identifier, 2),
                             f"{REQUEST}/{identifier}/decline": 3}
                if path in decisions:
                    status = decisions[path]
                    record.update(status=status, modifiedBy={"id": 1, "email": PRIVATE_EMAIL})
                    for season in record["seasons"]:
                        season["status"] = status
                    return ProviderResponse(200, record)
        return ProviderResponse(404, {"message": PRIVATE_EMAIL})

    def assert_redacted(self, wire):
        for marker in (PRIVATE_TITLE, PRIVATE_USER, PRIVATE_EMAIL, PRIVATE_ROOT,
                       ACTION_TOKEN, KEY, self.seerr.url, str(self.home)):
            self.assertNotIn(marker, wire)

    def report(self, name, arguments, *, denied=False):
        result = self.call(name, arguments)
        self.assert_redacted(json.dumps(result))
        self.assertEqual(bool(result.get("isError")), denied, result)
        return result["structuredContent"]

    def approve(self, name, arguments, *, scope=None):
        preview = self.report(name, arguments)
        self.assertEqual(preview["state"], "pending")
        code, terminal = self.local("approve", preview["plan_id"])
        self.assertEqual(code, 0, terminal)
        self.assertIn(name, terminal)
        self.assert_redacted(terminal)
        if scope is not None:
            owner, _ = json.JSONDecoder().raw_decode(terminal)
            for key, value in scope.items():
                self.assertEqual(preview["scope"][key], value)
                self.assertEqual(owner["scope"][key], value)
        return {"plan_id": preview["plan_id"]}

    def assert_writes(self, *expected):
        writes = [r for r in self.seerr.requests if r.method != "GET"]
        self.assertEqual(
            [(r.method, r.path, r.headers.get("x-api-user"), r.json() if r.body else None)
             for r in writes],
            [("POST", path, str(actor), body) for path, actor, body in expected],
        )
        for request in self.seerr.requests:
            self.assertEqual(request.headers.get("x-api-key"), KEY)
            self.assertEqual(request.query, {})

    def test_creates_only_exact_normal_quality_movie_or_one_tv_season_as_requester(self):
        for tool, args, expected in (
            (REQUEST_MOVIE, MOVIE_ARGS, {"mediaType": "movie", "mediaId": 401}),
            (REQUEST_SEASON, SEASON_ARGS, {"mediaType": "tv", "mediaId": 402, "seasons": [2]}),
        ):
            with self.subTest(tool=tool):
                start = len(self.seerr.requests)
                scope = {"tmdb_id": args["target_id"], "limited_requester": True,
                         "acquisition_risk": True}
                if "season" in args:
                    scope["season"] = args["season"]
                plan = self.approve(tool, args, scope=scope)
                submitted = self.report("action_execute", plan)
                self.assertIn(submitted["state"], {"accepted", "verified"})
                job = submitted["job_id"]
                self.assertEqual(self.report("action_verify", plan)["state"], "verified")
                self.assertTrue(all(r.headers.get("x-api-user") == "2"
                                    for r in self.seerr.requests[start:]))
                self.assertIn(f"{REQUEST}/{job}", [r.path for r in self.seerr.requests[start:]])
                self.report("action_execute", plan, denied=True)
                self.report(tool, args, denied=True)
                self.assertEqual([r.json() for r in self.seerr.requests[start:] if r.method == "POST"],
                                 [expected])
        self.assert_writes((REQUEST, 2, {"mediaType": "movie", "mediaId": 401}),
                           (REQUEST, 2, {"mediaType": "tv", "mediaId": 402, "seasons": [2]}))
        self.assert_redacted(self.journal.read_bytes().decode(errors="ignore"))

    def test_approval_names_the_whole_4k_scope_and_dispatches_only_as_manager(self):
        plan = self.approve(APPROVE, APPROVE_ARGS, scope={
            "media_id": 791, "tmdb_id": 501, "media_type": "tv", "is_4k": True, "seasons": [2, 3],
        })
        submitted = self.report("action_execute", plan)
        self.assertIn(submitted["state"], {"accepted", "verified"})
        self.assertEqual(submitted["job_id"], 91)
        self.assertEqual(self.report("action_verify", plan)["state"], "verified")
        self.report("action_execute", plan, denied=True)
        self.report(APPROVE, APPROVE_ARGS, denied=True)
        self.assertTrue(all(r.headers.get("x-api-user") == "1" for r in self.seerr.requests))
        self.assert_writes((f"{REQUEST}/91/approve", 1, None))
        self.assert_redacted(self.journal.read_bytes().decode(errors="ignore"))

    def test_decline_stays_available_without_readiness_but_risky_actions_do_not(self):
        create = self.approve(REQUEST_MOVIE, MOVIE_ARGS)
        approve = self.approve(APPROVE, APPROVE_ARGS)
        self.ready_file.unlink()
        for plan in (create, approve):
            self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        for name, arguments in ((REQUEST_MOVIE, MOVIE_ARGS), (REQUEST_SEASON, SEASON_ARGS),
                                (APPROVE, APPROVE_ARGS)):
            self.report(name, arguments, denied=True)
        start = len(self.seerr.requests)
        plan = self.approve(DECLINE, DECLINE_ARGS, scope={"is_4k": False})
        submitted = self.report("action_execute", plan)
        self.assertIn(submitted["state"], {"accepted", "verified"})
        self.assertEqual(self.report("action_verify", plan)["state"], "verified")
        self.assertTrue(all(r.headers.get("x-api-user") == "1" for r in self.seerr.requests[start:]))
        self.assert_writes((f"{REQUEST}/92/decline", 1, None))

    def test_requester_identity_and_even_other_eligible_permissions_are_rechecked(self):
        plan = self.approve(REQUEST_MOVIE, MOVIE_ARGS)
        self.actors["2"]["permissions"] = 262_144
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        self.actors["2"]["permissions"] = 32
        plan = self.approve(REQUEST_SEASON, SEASON_ARGS)
        self.actors["2"]["id"] = 7
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        self.assert_writes()

    def test_creator_rejects_privilege_drift_quota_override_and_unavailable_media(self):
        for permission in (2, 16, 32 | 64, 32 | 131_072, 32 | (1 << 29)):
            with self.subTest(permission=permission):
                self.actors["2"]["permissions"] = permission
                self.report(REQUEST_MOVIE, MOVIE_ARGS, denied=True)
        self.actors["2"]["permissions"] = 32
        self.quota["movie"]["restricted"] = True
        self.report(REQUEST_MOVIE, MOVIE_ARGS, denied=True)
        self.quota["movie"]["restricted"] = False
        self.catalog[("movie", 401)]["mediaInfo"] = {
            "id": 801, "tmdbId": 401, "mediaType": "movie", "status": 5, "requests": [],
        }
        self.report(REQUEST_MOVIE, MOVIE_ARGS, denied=True)
        self.report(REQUEST_SEASON, {"target_id": 402, "season": 4}, denied=True)
        self.assert_writes()

    def test_decision_rechecks_status_quality_and_every_approved_season(self):
        plan = self.approve(APPROVE, APPROVE_ARGS)
        self.records[91]["seasons"].pop()
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        plan = self.approve(APPROVE, APPROVE_ARGS)
        self.records[91]["is4k"] = False
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        plan = self.approve(DECLINE, DECLINE_ARGS)
        self.records[92]["status"] = 2
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        self.assert_writes()

    def test_caller_overrides_and_advanced_provider_routes_are_denied(self):
        for name, arguments, override in (
            (REQUEST_MOVIE, MOVIE_ARGS, {"requester_id": 1}),
            (REQUEST_SEASON, SEASON_ARGS, {"seasons": [2, 3]}),
            (REQUEST_MOVIE, MOVIE_ARGS, {"is4k": True}),
            (APPROVE, APPROVE_ARGS, {"rootFolder": PRIVATE_ROOT}),
            (DECLINE, DECLINE_ARGS, {"userId": 2}),
        ):
            self.report(name, {**arguments, **override}, denied=True)
        self.assertEqual(self.seerr.requests, [])
        self.records[91]["rootFolder"] = PRIVATE_ROOT
        self.report(APPROVE, APPROVE_ARGS, denied=True)
        self.records[92]["ignoreQuota"] = True
        self.report(DECLINE, DECLINE_ARGS, denied=True)
        self.assert_writes()

    def test_mismatched_creation_acknowledgment_cannot_authorize_another_post(self):
        self.creation_ack = {"requestedBy": {"id": 77, "email": PRIVATE_EMAIL}}
        plan = self.approve(REQUEST_MOVIE, MOVIE_ARGS)
        self.assertEqual(self.report("action_execute", plan)["state"], "unknown")
        self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
        self.report("action_execute", plan, denied=True)
        self.report(REQUEST_MOVIE, MOVIE_ARGS, denied=True)
        self.assert_writes((REQUEST, 2, {"mediaType": "movie", "mediaId": 401}))

    def test_existing_media_and_failed_arr_handoff_have_distinct_approval_results(self):
        for identifier, provider_status, state, result in (
            (91, 5, "verified", "seerr_request_completed"),
            (92, 4, "failed", "seerr_handoff_failed"),
        ):
            with self.subTest(provider_status=provider_status):
                self.approval_status[identifier] = provider_status
                plan = self.approve(APPROVE, {"target_id": identifier})
                submitted = self.report("action_execute", plan)
                self.assertEqual(submitted["state"], state)
                self.assertEqual(submitted["result"], result)
                self.assertEqual(submitted["job_id"], identifier)
                self.report("action_execute", plan, denied=True)
        self.assert_writes((f"{REQUEST}/91/approve", 1, None),
                           (f"{REQUEST}/92/approve", 1, None))

    def test_readback_outage_preserves_acceptance_and_later_arr_failure_can_be_verified(self):
        plan = self.approve(APPROVE, APPROVE_ARGS)
        self.readback_unavailable.add(91)
        submitted = self.report("action_execute", plan)
        self.assertEqual(submitted["state"], "accepted")
        self.assertEqual(submitted["job_id"], 91)
        self.assertEqual(self.report("action_verify", plan)["state"], "accepted")
        self.readback_unavailable.clear()
        self.records[91]["status"] = 4
        observed = self.report("action_verify", plan)
        self.assertEqual(observed["state"], "failed")
        self.assertEqual(observed["result"], "seerr_handoff_failed")
        self.assert_writes((f"{REQUEST}/91/approve", 1, None))

    def test_decision_readback_rejects_replaced_requester_after_restart(self):
        plan = self.approve(APPROVE, APPROVE_ARGS, scope={
            "media_id": 791, "tmdb_id": 501, "media_type": "tv", "is_4k": True, "seasons": [2, 3],
        })
        self.readback_unavailable.add(91)
        submitted = self.report("action_execute", plan)
        self.assertEqual(submitted["state"], "accepted")
        self.assertNotIn("requester", json.dumps(submitted["scope"]))
        config = self.config_path.read_text(encoding="utf-8")
        self.start(config)
        self.readback_unavailable.clear()
        self.records[91]["requestedBy"]["id"] = 24
        self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
        self.assert_writes((f"{REQUEST}/91/approve", 1, None))
        self.records[91]["requestedBy"]["id"] = 23
        self.assertEqual(self.report("action_verify", plan)["state"], "verified")
