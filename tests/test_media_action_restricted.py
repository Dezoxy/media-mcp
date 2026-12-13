"""Exercise the five conditional provider operations and one-time delivery."""

from datetime import datetime, timedelta, timezone

import json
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
MOVIES = "/api/providers/movies/guarded"
EPISODES = "/api/providers/episodes/guarded"
INVITATION_ORIGIN = "https://synthetic-invite.example.test"
INVITATION_CODE = "AB12CD34EF"
INVITATION_URL = f"{INVITATION_ORIGIN}/j/{INVITATION_CODE}"
PROVIDER_KEYS = {
    "wizarr": "synthetic-wizarr-key",
    "bazarr": "synthetic-guarded-bazarr-key",
    "recovery": "synthetic-guarded-recovery-key",
}
REVISION = "ab" * 32
CHANGED_REVISION = "cd" * 32
FINGERPRINT = "ef" * 32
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
DELETE_SELECTION = {"target_id": 42, "remove_record": True}
REPLACE_SELECTION = {"target_id": 42, "release_id": 8}


class MediaActionRestricted(ActionServer):
    def setUp(self):
        super().setUp()
        self.revision = REVISION
        self.offline_verified = True
        self.metadata_verified = True
        self.override = {}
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
            + self.config(OPERATIONS, **(settings if settings is not None else self.settings))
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
            for route, expected in (
                ("/v1/delete", {"id": 42, "remove_record": True}),
                ("/v1/replace", {"id": 42, "release_id": 8}),
            ):
                evidence = {
                    "id": 42, "arr_id": 111, "file_id": 222, "media_type": "movie",
                    "size": 3333, "offline_verified": self.offline_verified,
                    "metadata_verified": self.metadata_verified,
                    "remove_record": expected.get("remove_record", False),
                    "release_id": expected.get("release_id"), "revision": self.revision,
                    "path": PRIVATE,
                }
                if path == f"{route}/preview" and data == expected:
                    return ProviderResponse(200, evidence)
                if path == route and data == {**expected, "revision": self.revision}:
                    return self.override.get(route) or ProviderResponse(200, {
                        **evidence, "status": "completed",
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
        evidence = {
            "id": 71, "candidateId": 81, "provider": "synthetic_provider", "language": "en",
            "forced": False, "hearingImpaired": True, "fingerprint": FINGERPRINT, "path": PRIVATE,
        }
        for path, target in ((MOVIES, "radarrid"), (EPISODES, "episodeid")):
            body = {target: 71, "candidateid": 81}
            if request.path != path:
                continue
            if request.method == "GET" and not request.body and request.query == {
                key: [str(value)] for key, value in body.items()
            }:
                return ProviderResponse(200, evidence)
            if request.method == "POST" and not request.query and request.json() == {
                **body, "fingerprint": FINGERPRINT,
            }:
                return self.override.get(path) or ProviderResponse(200, {
                    **evidence, "status": "completed",
                })
        return ProviderResponse(404, {"message": PRIVATE})

    def assert_private(self, wire, *, delivered=False):
        for marker in (
            ACTION_TOKEN, *PROVIDER_KEYS.values(), REVISION, CHANGED_REVISION, FINGERPRINT, PRIVATE,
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

    def test_subtitle_download_pins_exact_candidate_and_namespace(self):
        self.start(self.actions_config())
        commands = []
        for kind, path, target in (("movie", MOVIES, "radarrid"), ("episode", EPISODES, "episodeid")):
            with self.subTest(kind=kind):
                plan = self.plan(DOWNLOAD, {"target_id": 71, "media_type": kind, "candidate_id": 81})
                self.assertEqual(plan["review"]["scope"], {
                    "media_type": kind, "candidate_id": 81, "language": "en",
                    "forced": False, "hearing_impaired": True, "overwrite": False,
                })
                query = {target: ["71"], "candidateid": ["81"]}
                commands.append(("GET", path, query))
                self.assert_requests("bazarr", commands)
                self.assertEqual(self.report(CONFIRM, plan)["state"], "verified")
                self.report(CONFIRM, plan, denied=True)
                commands.extend([
                    ("GET", path, query),
                    ("POST", path, {target: 71, "candidateid": 81, "fingerprint": FINGERPRINT}),
                ])
                self.assert_requests("bazarr", commands)
        self.assert_journal_private()

    def test_exact_recovery_commands_and_stale_or_replayed_review(self):
        self.start(self.actions_config())
        commands = []
        for operation, args, path, body in (
            (DELETE, DELETE_SELECTION, "/v1/delete", {"id": 42, "remove_record": True}),
            (REPLACE, REPLACE_SELECTION, "/v1/replace", {"id": 42, "release_id": 8}),
        ):
            with self.subTest(operation=operation):
                plan = self.plan(operation, args)
                self.assertEqual(plan["review"]["scope"], {
                    "media_type": "movie", "arr_id": 111, "file_id": 222, "size_bytes": 3333,
                    "offline_copy_verified": True, "metadata_verified": True,
                    "remove_record": body.get("remove_record", False),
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
            ("POST", "/v1/replace/preview", {"id": 42, "release_id": 8}),
        ] * 2)
        self.assert_journal_private()

    def test_missing_offline_copy_or_metadata_fails_closed(self):
        self.start(self.actions_config())
        delete = self.plan(DELETE, DELETE_SELECTION)
        self.offline_verified = False
        self.assertEqual(self.report(CONFIRM, delete)["state"], "stale")
        self.report(DELETE, DELETE_SELECTION, denied=True)
        self.offline_verified = True
        self.metadata_verified = False
        self.report(REPLACE, REPLACE_SELECTION, denied=True)
        self.assert_requests("recovery", [
            ("POST", "/v1/delete/preview", {"id": 42, "remove_record": True}),
        ] * 3 + [("POST", "/v1/replace/preview", {"id": 42, "release_id": 8})])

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
