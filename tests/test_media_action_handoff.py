"""Carry a verified search into independent diagnostics with separate credentials."""

import json
import time

from action_support import ACTION_TOKEN
from actions_engine import ActionServer, ProviderResponse
import test_media_action_acquire as acquisition
from test_media_arr import page

READ_KEY = "synthetic-handoff-read-key"
DIAGNOSTIC_TOKEN = "synthetic-handoff-diagnostic-token-2026"


class SharedMovie(acquisition.AcquisitionProvider):
    """Expose the same synthetic catalogue to two differently scoped clients."""

    def respond(self, request):
        key = request.headers.get("x-api-key")
        if key == self.key:
            return super().respond(request)
        if key != READ_KEY or request.method != "GET":
            return ProviderResponse(403, {})
        if request.path == self.resource and request.query == {"tmdbId": ["88"]}:
            return ProviderResponse(200, [self.movie])
        if request.path == "/api/v3/queue" and request.query.get("pageSize") == ["10"]:
            return ProviderResponse(200, page())
        return ProviderResponse(404, {})


class MediaActionHandoff(ActionServer):
    def test_completed_search_can_still_leave_the_exact_title_missing(self):
        arr = SharedMovie(self, "radarr")
        arr.movie["title"] = "Example Movie"
        readiness = self.home / "sample.json"
        readiness.write_text(json.dumps({
            "observed_at": int(time.time()), "playback_idle": True,
            "maintenance_clear": True, "storage_healthy": True,
        }), encoding="utf-8")
        readiness.chmod(0o600)
        config = {k: arr.settings[k] for k in ("url", "api_key_file")}
        self.start('readiness_file = "sample.json"\n' + self.config([acquisition.MOVIE], radarr=config))
        proposal = self.call(acquisition.MOVIE, {"target_id": 22})["structuredContent"]
        self.assertEqual(proposal["state"], "pending")
        plan = {"plan_id": proposal["plan_id"]}
        self.assertEqual(self.local("approve", plan["plan_id"])[0], 0)
        submitted = self.call("action_execute", plan)["structuredContent"]
        self.assertEqual(submitted["state"], "accepted")
        arr.jobs[submitted["job_id"]].update(status="completed", result="successful")
        self.assertEqual(self.call("action_verify", plan)["structuredContent"]["state"], "verified")
        before = len(arr.requests)
        advice = self.call("action_follow_up", plan)["structuredContent"]
        self.assertEqual(len(arr.requests), before)
        self.assertFalse(advice["repair_confirmed"])
        check, = advice["diagnostic_checks"]
        self.assertEqual(check, {"tool": "media_trace_movie", "arguments": {"tmdb_id": 88}})
        self.assertTrue(all(r.headers.get("x-api-key") == arr.key for r in arr.requests))
        self.assertEqual([r.path for r in arr.requests if r.method != "GET"], [acquisition.COMMAND])
        self.stop()

        journal = self.journal.read_bytes()
        self.launch(("--http",), {
            "HOME": str(self.home), "MEDIA_MCP_BIND": self.bind,
            "MEDIA_MCP_HTTP_TOKEN": DIAGNOSTIC_TOKEN,
            "RADARR_URL": config["url"], "RADARR_TOKEN": READ_KEY,
        }, token=DIAGNOSTIC_TOKEN)
        report = self.call(check["tool"], check["arguments"])["structuredContent"]
        library = report["library"]["data"]
        self.assertTrue(library["found"])
        self.assertEqual((library["movie_id"], library["tmdb_id"]), (22, 88))
        self.assertIs(library["has_file"], False)
        self.assertEqual(report["queue"]["status"], "ok")
        self.assertEqual(report["queue"]["data"]["items"], [])
        self.assertCountEqual(
            [(r.method, r.path, r.headers.get("x-api-key")) for r in arr.requests[before:]],
            [("GET", arr.resource, READ_KEY), ("GET", "/api/v3/queue", READ_KEY)],
        )
        self.assertEqual(self.journal.read_bytes(), journal)
        for marker in (plan["plan_id"], ACTION_TOKEN, DIAGNOSTIC_TOKEN, arr.key, READ_KEY):
            self.assertNotIn(marker, json.dumps(report))
