"""Verify the owner summary is read-only, bounded and free of private action data."""

from concurrent.futures import ThreadPoolExecutor
import http.client
import json
import threading
import time

from action_support import ACTION_TOKEN
from actions_engine import ActionServer
import test_media_action_acquire as acquisition

SUMMARY = "action_summary"
STATES = (
    "pending", "approved", "dispatching", "accepted", "running", "verified",
    "failed", "unknown", "expired", "stale", "resolved",
)


class PausedAcquisition(acquisition.AcquisitionProvider):
    def __init__(self, server, name):
        self.received = threading.Event()
        self.release = threading.Event()
        server.addCleanup(self.release.set)
        super().__init__(server, name)

    def respond(self, request):
        response = super().respond(request)
        if (request.method, request.path) == ("POST", acquisition.COMMAND):
            self.received.set()
            self.release.wait(10)
        return response


class MediaActionSummary(ActionServer):
    def setUp(self):
        super().setUp()
        self.sonarr = acquisition.AcquisitionProvider(self, "sonarr")
        self.radarr = PausedAcquisition(self, "radarr")
        self.arr = (self.sonarr, self.radarr)
        self.private_ids = []
        readiness = self.home / "ready.json"
        readiness.write_text(json.dumps({
            "observed_at": int(time.time()), "playback_idle": True,
            "storage_healthy": True, "maintenance_clear": True,
        }), encoding="utf-8")
        readiness.chmod(0o600)
        self.policy = 'readiness_file = "ready.json"\n' + self.config(
            [acquisition.EPISODE, acquisition.MOVIE],
            **{arr.name: {key: arr.settings[key] for key in ("url", "api_key_file")}
               for arr in self.arr},
        )
        self.start(self.policy)

    def requests(self):
        return tuple(len(arr.requests) for arr in self.arr)

    def assert_private_data_absent(self, reply):
        wire = json.dumps(reply)
        for marker in (ACTION_TOKEN, acquisition.PRIVATE, acquisition.ROOT, str(self.home),
                       acquisition.EPISODE, acquisition.MOVIE, self.sonarr.key, self.radarr.key,
                       self.sonarr.settings["url"], self.radarr.settings["url"], *self.private_ids):
            self.assertNotIn(marker, wire)

    def report(self, name, arguments=None):
        result = self.call(name, arguments)
        self.assertFalse(result.get("isError"), result)
        return result["structuredContent"]

    def approve(self, operation, arguments):
        plan = self.report(operation, arguments)
        self.assertEqual(plan["state"], "pending")
        plan_id = plan["plan_id"]
        self.private_ids.append(plan_id)
        code, terminal = self.local("approve", plan_id)
        self.assertEqual(code, 0, terminal)
        return {"plan_id": plan_id}

    def assert_summary(self, *, retained=None, events=None, proposals=0, claims=0,
                       interrupted=0, dispatches=0):
        before = self.requests()
        now = int(time.time())
        result = self.call(SUMMARY)
        self.assertFalse(result.get("isError"), result)
        self.assert_private_data_absent(result)
        self.assertLess(len(json.dumps(result)), 4096)
        summary = result["structuredContent"]
        observed = summary["observed_at"]
        self.assertIs(type(observed), int)
        self.assertGreaterEqual(observed, now)
        self.assertLessEqual(observed, int(time.time()))
        retained = {**dict.fromkeys(STATES, 0), **(retained or {})}
        events = {**dict.fromkeys(STATES, 0), **(events or {})}
        open_states = {state: retained[state] for state in ("accepted", "running", "unknown")}
        self.assertEqual(summary, {
            "observed_at": observed,
            "events_24h": {"window_seconds": 86400, "by_state": events,
                           "interrupted_dispatches": interrupted},
            "retained_plans": {"total": sum(retained.values()), "by_state": retained},
            "unresolved": {**open_states, "total": sum(open_states.values()),
                           "unknown_older_than_24h": 0},
            "capacity": {"active_dispatches": dispatches, "dispatch_limit": 1},
            "quotas": {
                "proposals": {"used": proposals, "limit": 20, "window_seconds": 3600},
                "dispatch_claims": {"used": claims, "limit": 3, "window_seconds": 60},
            },
        })
        self.assertEqual(self.requests(), before)

    def test_owner_summary_has_empty_input_schema_and_fixed_zero_aggregates(self):
        tools = {tool["name"]: tool for tool in self.request("tools/list", {})["tools"]}
        definition = tools[SUMMARY]
        self.assertEqual(definition["inputSchema"].get("properties", {}), {})
        self.assertIs(definition["inputSchema"]["additionalProperties"], False)
        self.assertIs(definition["annotations"]["readOnlyHint"], True)
        self.assertIs(definition["annotations"]["destructiveHint"], False)
        self.assert_summary()
        result = self.call(SUMMARY, {"target_id": acquisition.PRIVATE})
        self.assertTrue(result["isError"], result)
        self.assert_private_data_absent(result)
        status, _, _ = self.send({
            "id": 20, "method": "tools/call", "params": {"name": SUMMARY, "arguments": {}},
        }, token=None)
        self.assertEqual(status, 401)
        self.assertEqual(self.requests(), (0, 0))

    def test_advisory_only_mode_exposes_no_action_summary(self):
        self.start('allow = ["plex_stop_session"]\n')
        names = {tool["name"] for tool in self.request("tools/list", {})["tools"]}
        self.assertNotIn(SUMMARY, names)
        response = self.exchange("tools/call", {"name": SUMMARY, "arguments": {}})
        self.assertIn("error", response)
        self.assert_private_data_absent(response)
        self.assertEqual(self.requests(), (0, 0))

    def test_verified_active_interrupted_and_resolved_counts_survive_restart(self):
        episode = self.approve(acquisition.EPISODE, acquisition.EPISODE_ARGS)
        job = self.report("action_execute", episode)["job_id"]
        self.sonarr.jobs[job].update(status="completed", result="successful")
        self.assertEqual(self.report("action_verify", episode)["state"], "verified")

        movie = self.approve(acquisition.MOVIE, acquisition.MOVIE_ARGS)
        events = {"pending": 2, "approved": 2, "dispatching": 2, "accepted": 1, "verified": 1}
        with ThreadPoolExecutor(max_workers=1) as pool:
            dispatched = pool.submit(self.call, "action_execute", movie)
            try:
                self.assertTrue(self.radarr.received.wait(3))
                self.assert_summary(retained={"verified": 1, "dispatching": 1}, events=events,
                                    proposals=2, claims=2, dispatches=1)
                self.assert_private_data_absent(self.stop())
                with self.assertRaises((OSError, http.client.HTTPException)):
                    dispatched.result(timeout=5)
            finally:
                self.radarr.release.set()
        self.start(self.policy)
        events["unknown"] = 1
        self.assert_summary(retained={"verified": 1, "unknown": 1}, events=events,
                            proposals=2, claims=2, interrupted=1)

        code, terminal = self.local("resolve", movie["plan_id"])
        self.assertEqual(code, 0, terminal)
        events["resolved"] = 1
        self.assert_summary(retained={"verified": 1, "resolved": 1}, events=events,
                            proposals=2, claims=2, interrupted=1)
        for arr in self.arr:
            self.assertEqual([r.path for r in arr.requests if r.method == "POST"],
                             [acquisition.COMMAND])
