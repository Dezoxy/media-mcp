"""Verify exact Arr monitoring writes and bounded refresh-job tracking."""

import json
import time

from action_support import ACTION_TOKEN
from actions_engine import ActionServer, ProviderResponse

PRIVATE = "synthetic-arr-private-label_16"
PRIVATE_PATH = "/synthetic-private-library/arr-item"
COMMAND = "/api/v3/command"


class ArrProvider:
    def __init__(self, server, name, entity, identity, editor_status):
        self.name = name
        self.identity = identity
        self.editor_status = editor_status
        self.apply_editor = True
        self.item_path = f"/api/v3/{entity}/12"
        self.editor_path = f"/api/v3/{entity}/editor"
        self.monitor_tool = f"{name}_set_{entity}_monitored"
        self.refresh_tool = f"{name}_refresh_{entity}"
        self.id_field = f"{entity}Ids"
        self.item = {
            "id": 12, identity: 56, "monitored": False, "title": PRIVATE, "path": PRIVATE_PATH,
        }
        self.refresh_body = {"name": f"Refresh{entity.title()}", self.id_field: [12]}
        self.job_path = f"{COMMAND}/81"
        self.job = {
            "id": 81, "name": self.refresh_body["name"], "body": self.refresh_body.copy(),
            "status": "queued", "result": "unknown", "message": PRIVATE,
        }
        self.key = f"synthetic-{name}-write-key_16"
        fixture = server.mock_provider(self.respond)
        self.requests = fixture.requests
        self.settings = {
            "url": fixture.url, "api_key_file": server.secret_file(f"{name}.key", self.key),
        }

    def respond(self, request):
        route = request.method, request.path
        if route == ("GET", self.item_path):
            return ProviderResponse(200, self.item.copy())
        if route == ("PUT", self.editor_path):
            updated = {**self.item, "monitored": request.json()["monitored"]}
            if self.apply_editor:
                self.item = updated
            return ProviderResponse(self.editor_status, [updated])
        if route == ("POST", COMMAND):
            return ProviderResponse(201, self.job.copy())
        if route == ("GET", self.job_path):
            return ProviderResponse(getattr(self,"job_status",200), self.job.copy())
        return ProviderResponse(404, {"message": PRIVATE})


class MediaActionArr(ActionServer):
    def setUp(self):
        super().setUp()
        self.sonarr = ArrProvider(self, "sonarr", "series", "tvdbId", 202)
        self.radarr = ArrProvider(self, "radarr", "movie", "tmdbId", 200)
        self.arr = (self.sonarr, self.radarr)
        self.ready_file = self.home / "ready.json"
        self.write_readiness()
        self.start(self.policy())

    def policy(self, *, readiness=True):
        operations = [tool for arr in self.arr for tool in (arr.monitor_tool, arr.refresh_tool)]
        policy = self.config(operations, **{arr.name: arr.settings for arr in self.arr})
        return 'readiness_file = "ready.json"\n' + policy if readiness else policy

    def write_readiness(self, **changes):
        fields = {
            "observed_at": int(time.time()), "playback_idle": True,
            "storage_healthy": True, "maintenance_clear": True, **changes,
        }
        self.ready_file.write_text(json.dumps(fields), encoding="utf-8")
        self.ready_file.chmod(0o600)

    def assert_redacted(self, wire):
        for marker in (PRIVATE, PRIVATE_PATH, ACTION_TOKEN, str(self.home)):
            self.assertNotIn(marker, wire)
        for arr in self.arr:
            self.assertNotIn(arr.key, wire)
            self.assertNotIn(arr.settings["url"], wire)

    def report(self, name, arguments):
        result = self.call(name, arguments)
        self.assert_redacted(json.dumps(result))
        self.assertFalse(result.get("isError"), result)
        return result["structuredContent"]

    def approve(self, name, **arguments):
        plan = self.report(name, {"target_id": 12, **arguments})
        self.assertEqual(plan["state"], "pending")
        code, terminal = self.local("approve", plan["plan_id"])
        self.assertEqual(code, 0, terminal)
        self.assertIn(name, terminal)
        self.assert_redacted(terminal)
        return {"plan_id": plan["plan_id"]}

    def assert_requests(self, arr, *routes):
        self.assertEqual([(r.method, r.path) for r in arr.requests], list(routes))
        for request in arr.requests:
            self.assertEqual(request.query, {})
            self.assertEqual(request.headers.get("x-api-key"), arr.key)
            self.assertNotIn("authorization", request.headers)

    def assert_no_writes(self):
        for arr in self.arr:
            self.assertTrue(all(request.method == "GET" for request in arr.requests))

    def test_monitoring_changes_exactly_one_series_or_movie_then_verifies(self):
        for arr in self.arr:
            with self.subTest(provider=arr.name):
                plan = self.approve(arr.monitor_tool, monitored=True)
                self.assertEqual(self.report("action_execute", plan)["state"], "verified")
                self.assert_requests(arr, ("GET", arr.item_path), ("GET", arr.item_path),
                                     ("PUT", arr.editor_path), ("GET", arr.item_path))
                self.assertEqual(arr.requests[2].json(), {arr.id_field: [12], "monitored": True})

                no_op = self.call(arr.monitor_tool, {"target_id": 12, "monitored": True})
                self.assert_redacted(json.dumps(no_op))
                self.assertNotIn("plan_id", no_op.get("structuredContent", {}))
                self.assertEqual([r.method for r in arr.requests].count("PUT"), 1)

    def test_refresh_tracks_only_the_accepted_job_then_checks_exact_item(self):
        for arr in self.arr:
            with self.subTest(provider=arr.name):
                plan = self.approve(arr.refresh_tool)
                accepted = self.report("action_execute", plan)
                self.assertEqual(accepted["state"], "accepted")
                self.assertEqual(accepted["job_id"], 81)
                arr.job["status"] = "started"
                self.assertEqual(self.report("action_verify", plan)["state"], "running")
                arr.job.update(status="completed", result="successful")
                self.assertEqual(self.report("action_verify", plan)["state"], "verified")
                self.assert_requests(arr, ("GET", arr.item_path), ("GET", arr.item_path),
                                     ("POST", COMMAND), ("GET", arr.job_path),
                                     ("GET", arr.job_path), ("GET", arr.item_path))
                self.assertEqual(arr.requests[2].json(), arr.refresh_body)
        self.assert_redacted(self.journal.read_bytes().decode(errors="ignore"))

    def test_editor_acknowledgment_needs_readback_without_resending(self):
        arr = self.radarr
        arr.apply_editor = False
        plan = self.approve(arr.monitor_tool, monitored=True)
        self.assertEqual(self.report("action_execute", plan)["state"], "accepted")
        self.assertEqual(self.report("action_verify", plan)["state"], "accepted")
        arr.item["monitored"] = True
        self.assertEqual(self.report("action_verify", plan)["state"], "verified")
        self.assert_requests(arr, ("GET", arr.item_path), ("GET", arr.item_path),
                             ("PUT", arr.editor_path), ("GET", arr.item_path),
                             ("GET", arr.item_path), ("GET", arr.item_path))

    def test_unavailable_poll_preserves_last_confirmed_state(self):
        arr = self.sonarr
        plan = self.approve(arr.refresh_tool)
        self.assertEqual(self.report("action_execute", plan)["state"], "accepted")
        for state, status, next_state in (("accepted", "started", "running"),
                                           ("running", "completed", "verified")):
            arr.job_status = 503
            failed = self.call("action_verify", plan)
            self.assertTrue(failed.get("isError"), failed)
            self.assert_redacted(json.dumps(failed))
            self.assertEqual(self.report("action_status", plan)["state"], state)
            arr.job_status = 200
            arr.job.update(status=status, result="successful")
            self.assertEqual(self.report("action_verify", plan)["state"], next_state)
        self.assertEqual(sum(r.method == "POST" for r in arr.requests), 1)

    def test_wrong_job_id_or_scope_cannot_verify_a_refresh(self):
        for arr in self.arr:
            with self.subTest(provider=arr.name):
                plan = self.approve(arr.refresh_tool)
                self.assertEqual(self.report("action_execute", plan)["state"], "accepted")
                arr.job.update(status="completed", result="successful")
                if arr.name == "sonarr":
                    arr.job["id"] = 82
                else:
                    arr.job["body"] = {arr.id_field: [13]}
                self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
                self.assert_requests(arr, ("GET", arr.item_path), ("GET", arr.item_path),
                                     ("POST", COMMAND), ("GET", arr.job_path))

    def test_identity_change_blocks_dispatch_or_verified_completion(self):
        plan = self.approve(self.sonarr.monitor_tool, monitored=True)
        self.sonarr.item[self.sonarr.identity] += 1
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        self.assert_no_writes()

        plan = self.approve(self.radarr.refresh_tool)
        self.assertEqual(self.report("action_execute", plan)["state"], "accepted")
        self.radarr.job.update(status="completed", result="successful")
        self.radarr.item[self.radarr.identity] += 1
        self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
        self.assert_requests(self.radarr, ("GET", self.radarr.item_path),
                             ("GET", self.radarr.item_path), ("POST", COMMAND),
                             ("GET", self.radarr.job_path), ("GET", self.radarr.item_path))

    def test_missing_readiness_setting_keeps_discovery_and_blocks_refresh(self):
        self.start(self.policy(readiness=False))
        names = {tool["name"] for tool in self.request("tools/list", {})["tools"]}
        self.assertIn(self.sonarr.refresh_tool, names)
        result = self.call(self.sonarr.refresh_tool, {"target_id": 12})
        self.assert_redacted(json.dumps(result))
        if not result.get("isError"):
            plan = result["structuredContent"]
            code, terminal = self.local("approve", plan["plan_id"])
            self.assertEqual(code, 0, terminal)
            self.assert_blocked({"plan_id": plan["plan_id"]})
        self.assert_no_writes()

    def assert_blocked(self, plan):
        result = self.call("action_execute", plan)
        self.assert_redacted(json.dumps(result))
        self.assertEqual(result.get("structuredContent", {}).get("state"), "stale", result)
        self.assert_no_writes()

    def test_refresh_denies_missing_malformed_or_nonprivate_readiness_after_approval(self):
        for problem in ("missing", "malformed", "permission"):
            with self.subTest(problem=problem):
                self.write_readiness()
                plan = self.approve(self.sonarr.refresh_tool)
                if problem == "missing":
                    self.ready_file.unlink()
                elif problem == "malformed":
                    self.ready_file.write_text(f"{{invalid: {PRIVATE}", encoding="utf-8")
                else:
                    self.ready_file.chmod(0o644)
                self.assert_blocked(plan)

    def test_refresh_denies_stale_future_or_busy_readiness_after_approval(self):
        now = int(time.time())
        for overrides in ({"observed_at": now - 60}, {"observed_at": now + 60},
                          {"playback_idle": False}):
            with self.subTest(overrides=overrides):
                self.write_readiness()
                plan = self.approve(self.sonarr.refresh_tool)
                self.write_readiness(**overrides)
                self.assert_blocked(plan)
