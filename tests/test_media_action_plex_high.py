"""Exercise explicitly enabled Plex L3 plans against a synthetic provider."""

import json
import time

from action_support import ACTION_TOKEN
from actions_engine import ActionServer, ProviderResponse

SCAN = "plex_scan_library_path"
MATCH = "plex_fix_match"
STOP = "plex_stop_session"
OPERATIONS = [SCAN, MATCH, STOP]
TARGET = {"target_id": 42}
MATCH_TARGET = {**TARGET, "choice": 2}
SESSION_TARGET = {"target_id": 7}

KEY = "synthetic-plex-l3-key"
MACHINE = "synthetic-plex-l3-machine"
ROOT = "/synthetic-private-library"
DIRECTORY = f"{ROOT}/Sample & Movie"
ITEM = "/library/metadata/42"
CURRENT_GUID = "plex://movie/synthetic-current"
FIRST_GUID = "plex://movie/synthetic-first"
SECOND_GUID = "plex://movie/synthetic-second"
SECOND_NAME = "Synthetic Second Movie"
TITLE = "Synthetic Private Movie"
VIEWER = "Synthetic Private Viewer"
PLAYER = "Synthetic Private Player"
DEVICE_ID = "synthetic-private-player-ID"
SESSION_ID = "synthetic-private-session-ID"
STOP_PATH = "/status/sessions/terminate"
SCAN_PATH = "/library/sections/3/refresh"
MATCH_PATH = f"{ITEM}/match"
MATCHES_PATH = f"{ITEM}/matches"


class MediaActionPlexHigh(ActionServer):
    def setUp(self):
        super().setUp()
        self.item = {
            "ratingKey": "42", "key": ITEM, "type": "movie", "guid": CURRENT_GUID,
            "title": TITLE, "year": 2000, "Media": [{"Part": [{"file": f"{DIRECTORY}/file.mkv"}]}],
        }
        self.candidates = [
            {"guid": FIRST_GUID, "name": "Synthetic First Movie", "year": 2001},
            {"guid": SECOND_GUID, "name": SECOND_NAME, "year": 2002},
        ]
        self.session = {
            "sessionKey": 7, "ratingKey": "42", "title": TITLE,
            "Session": {"id": SESSION_ID},
            "User": {"id": 5, "title": VIEWER},
            "Player": {"machineIdentifier": DEVICE_ID, "title": PLAYER},
        }
        self.write_response = ProviderResponse(200, None)
        self.plex = self.mock_provider(self.respond)
        self.ready_file = self.home / "ready.json"
        self.readiness()
        key_file = self.secret_file("plex.key", KEY)
        self.start(
            'readiness_file = "ready.json"\n'
            f"execute_l3 = {json.dumps(OPERATIONS)}\n"
            + self.config(OPERATIONS, plex={"url": self.plex.url, "api_key_file": key_file})
        )

    def readiness(self, **overrides):
        self.ready_file.write_text(json.dumps({
            "observed_at": int(time.time()), "playback_idle": True,
            "storage_healthy": True, "maintenance_clear": True, **overrides,
        }), encoding="utf-8")
        self.ready_file.chmod(0o600)

    def respond(self, request):
        if request.headers.get("x-plex-token") != KEY:
            return ProviderResponse(401, {"message": TITLE})
        route = request.method, request.path
        reads = {
            ("GET", "/"): {"machineIdentifier": MACHINE},
            ("GET", "/library/sections"): {
                "size": 1, "Directory": [{"key": "3", "Location": [{"path": ROOT}]}],
            },
            ("GET", ITEM): {"size": 1, "librarySectionID": 3, "Metadata": [self.item]},
            ("GET", "/status/sessions"): {"size": 1, "Metadata": [self.session]},
            ("PUT", MATCHES_PATH): {
                "size": len(self.candidates), "librarySectionID": 3, "SearchResult": self.candidates,
            },
        }
        if route in reads and not request.query and not request.body:
            return ProviderResponse(200, {"MediaContainer": reads[route]})
        if route in {("POST", SCAN_PATH), ("PUT", MATCH_PATH), ("POST", STOP_PATH)}:
            return self.write_response
        return ProviderResponse(404, {"message": TITLE})

    def assert_redacted(self, wire):
        for marker in (
            KEY, ACTION_TOKEN, MACHINE, ROOT, CURRENT_GUID, FIRST_GUID, SECOND_GUID, SECOND_NAME,
            TITLE, VIEWER, PLAYER, DEVICE_ID, SESSION_ID, self.plex.url, str(self.home),
        ):
            self.assertNotIn(marker, wire)

    def report(self, name, args, *, denied=False):
        result = self.call(name, args)
        redacted = json.loads(json.dumps(result))
        if name == MATCH and not denied:
            response = redacted["structuredContent"]
            self.assertEqual(response.pop("selected_candidate")["title"], SECOND_NAME)
            # rmcp also emits the same JSON as text.
            for message in redacted["content"]:
                if message["type"] == "text":
                    body = json.loads(message["text"])
                    self.assertEqual(body.pop("selected_candidate")["title"], SECOND_NAME)
                    message["text"] = json.dumps(body)
        self.assert_redacted(json.dumps(redacted))
        self.assertEqual(bool(result.get("isError")), denied, result)
        return result["structuredContent"]

    def approve(self, operation, args):
        preview = self.report(operation, args)
        self.assertEqual(preview["state"], "pending")
        code, terminal = self.local("approve", preview["plan_id"])
        self.assertEqual(code, 0, terminal)
        self.assert_redacted(terminal)
        return {"plan_id": preview["plan_id"]}

    def assert_submissions(self, *expected):
        submissions = [
            (request.method, request.path, request.query, request.body)
            for request in self.plex.requests
            if request.method != "GET" and request.path != MATCHES_PATH
        ]
        self.assertEqual(submissions, [(*request, b"") for request in expected])
        for request in self.plex.requests:
            self.assertEqual(request.headers.get("x-plex-token"), KEY)
            self.assertEqual(request.headers.get("accept"), "application/json")
            self.assertNotIn("authorization", request.headers)
            self.assertNotIn("x-api-key", request.headers)
        for file in self.state.glob("actions.sqlite3*"):
            self.assert_redacted(file.read_bytes().decode(errors="ignore"))

    def test_scoped_requests_submit_once_after_approval(self):
        for operation, args in ((SCAN, TARGET), (MATCH, MATCH_TARGET), (STOP, SESSION_TARGET)):
            with self.subTest(operation=operation):
                plan = self.approve(operation, args)
                self.assertEqual(self.report("action_execute", plan)["state"], "accepted")
                self.assertEqual(self.report("action_verify", plan)["state"], "accepted")
                self.report("action_execute", plan, denied=True)
        self.assert_submissions(
            ("POST", SCAN_PATH, {"path": [DIRECTORY]}),
            ("PUT", MATCH_PATH, {"guid": [SECOND_GUID], "name": [SECOND_NAME], "year": ["2002"]}),
            ("POST", STOP_PATH, {"sessionId": [SESSION_ID]}),
        )
        self.assertEqual(
            [request.method for request in self.plex.requests if request.path == MATCHES_PATH],
            ["PUT", "PUT"],
        )

    def test_target_drift_invalidates_each_approval(self):
        scan = self.approve(SCAN, TARGET)
        self.item["Media"][0]["Part"][0]["file"] = f"{ROOT}/Moved Movie/file.mkv"
        self.assertEqual(self.report("action_execute", scan)["state"], "stale")

        rematch = self.approve(MATCH, MATCH_TARGET)
        self.candidates.reverse()
        self.assertEqual(self.report("action_execute", rematch)["state"], "stale")

        stop = self.approve(STOP, SESSION_TARGET)
        self.session["Session"]["id"] = "synthetic-reused-session-key"
        self.assertEqual(self.report("action_execute", stop)["state"], "stale")
        self.assert_submissions()

    def test_readiness_allows_terminating_active_playback_only(self):
        self.readiness(playback_idle=False)
        self.report(SCAN, TARGET, denied=True)
        self.report(MATCH, MATCH_TARGET, denied=True)
        stop = self.approve(STOP, SESSION_TARGET)
        self.readiness(playback_idle=False, storage_healthy=False)
        self.assertEqual(self.report("action_execute", stop)["state"], "stale")
        self.readiness(playback_idle=False, maintenance_clear=False)
        self.report(STOP, SESSION_TARGET, denied=True)
        self.readiness(playback_idle=False)
        stop = self.approve(STOP, SESSION_TARGET)
        self.assertEqual(self.report("action_execute", stop)["state"], "accepted")
        self.assert_submissions(("POST", STOP_PATH, {"sessionId": [SESSION_ID]}))

    def test_uncertain_submission_does_not_retry_or_claim_completion(self):
        plan = self.approve(STOP, SESSION_TARGET)
        self.write_response = ProviderResponse(503, {"message": TITLE})
        self.assertEqual(self.report("action_execute", plan)["state"], "unknown")
        self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
        self.report("action_execute", plan, denied=True)
        self.assert_submissions(("POST", STOP_PATH, {"sessionId": [SESSION_ID]}))

    def test_owned_inputs_cannot_be_overridden_by_callers(self):
        for operation, args in (
            (SCAN, {**TARGET, "path": DIRECTORY}),
            (MATCH, {**MATCH_TARGET, "guid": SECOND_GUID}),
            (MATCH, {**TARGET, "choice": 0}),
            (STOP, {**SESSION_TARGET, "sessionId": SESSION_ID}),
        ):
            with self.subTest(operation=operation):
                self.report(operation, args, denied=True)
        self.assertEqual(self.plex.requests, [])
