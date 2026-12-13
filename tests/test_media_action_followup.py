"""Verify that follow-up reads only the journal and suggests scoped diagnostics."""

import json
import time

from action_support import ACTION_TOKEN
from actions_engine import ActionServer
import test_media_action_acquire as acquisition

FOLLOW = "action_follow_up"
EPISODE_CHECKS = [
    {"tool": "media_trace_episode", "arguments": {"tvdb_id": 71, "season": 3, "episode": 1}},
    {"tool": "sonarr_queue", "arguments": {"page": 1}},
    {"tool": "sonarr_history", "arguments": {"page": 1}},
]
MOVIE_CHECK = {"tool": "media_trace_movie", "arguments": {"tmdb_id": 88}}


class MediaActionFollowUp(ActionServer):
    def setUp(self):
        super().setUp()
        self.sonarr = acquisition.AcquisitionProvider(self, "sonarr")
        self.radarr = acquisition.AcquisitionProvider(self, "radarr")
        self.arr = (self.sonarr, self.radarr)
        settings = {
            arr.name: {key: arr.settings[key] for key in ("url", "api_key_file")}
            for arr in self.arr
        }
        readiness = self.home / "ready.json"
        readiness.write_text(json.dumps({
            "observed_at": int(time.time()), "playback_idle": True,
            "storage_healthy": True, "maintenance_clear": True,
        }), encoding="utf-8")
        readiness.chmod(0o600)
        self.start('readiness_file = "ready.json"\n' + self.config(
            [acquisition.EPISODE, acquisition.SEASON, acquisition.MOVIE], **settings,
        ))

    def requests(self):
        return tuple(len(arr.requests) for arr in self.arr)

    def assert_redacted(self, wire, *additional):
        for marker in (ACTION_TOKEN, acquisition.PRIVATE, acquisition.ROOT, str(self.home),
                       self.sonarr.key, self.radarr.key, self.sonarr.settings["url"],
                       self.radarr.settings["url"], *additional):
            self.assertNotIn(marker, wire)

    def report(self, name, arguments, *, denied=False):
        result = self.call(name, arguments)
        self.assert_redacted(json.dumps(result))
        self.assertEqual(bool(result.get("isError")), denied, result)
        return result["structuredContent"]

    def propose(self, operation, arguments):
        return {"plan_id": self.report(operation, arguments)["plan_id"]}

    def approve(self, plan):
        code, terminal = self.local("approve", plan["plan_id"])
        self.assertEqual(code, 0, terminal)
        self.assert_redacted(terminal)

    def follow(self, plan, operation, state, step, checks=None):
        before = self.requests()
        report = self.report(FOLLOW, plan)
        self.assert_redacted(json.dumps(report), plan["plan_id"])
        self.assertNotIn("plan_id", report)
        self.assertEqual(report["operation"], operation)
        self.assertEqual(report["state"], state)
        self.assertEqual(report["owner_step"], step)
        self.assertEqual(report["source"], "journal_only")
        self.assertIs(report["executable"], False)
        self.assertIs(report["repair_confirmed"], False)
        if checks is not None:
            self.assertEqual(report["diagnostic_checks"], checks)
        self.assertEqual(self.report("action_status", plan)["state"], state)
        self.assertEqual(self.requests(), before)
        return report

    def test_episode_followup_tracks_lifecycle_then_recommends_scoped_diagnostics(self):
        operation = acquisition.EPISODE
        plan = self.propose(operation, acquisition.EPISODE_ARGS)
        self.follow(plan, operation, "pending", "local_review", [])
        self.report("action_execute", plan, denied=True)
        self.approve(plan)
        self.follow(plan, operation, "approved", "await_dispatch", [])
        submitted = self.report("action_execute", plan)
        self.follow(plan, operation, "accepted", "verify_once", [])
        job = self.sonarr.jobs[submitted["job_id"]]
        job["status"] = "started"
        self.assertEqual(self.report("action_verify", plan)["state"], "running")
        self.follow(plan, operation, "running", "verify_once", [])
        job.update(status="completed", result="successful")
        self.assertEqual(self.report("action_verify", plan)["state"], "verified")
        report = self.follow(plan, operation, "verified", "collect_diagnostics", EPISODE_CHECKS)
        self.assertEqual(report["target_id"], 12)
        self.assertEqual(report["scope"]["series_id"], 8)
        self.assertEqual(report["scope"]["tvdb_series_id"], 71)
        self.assertEqual(report["scope"]["tvdb_episode_id"], 991)
        self.assertEqual([r.path for r in self.sonarr.requests if r.method == "POST"],
                         [acquisition.COMMAND])

    def test_verified_movie_followup_uses_tmdb_not_internal_radarr_id(self):
        operation = acquisition.MOVIE
        plan = self.propose(operation, acquisition.MOVIE_ARGS)
        self.approve(plan)
        job = self.report("action_execute", plan)["job_id"]
        self.radarr.jobs[job].update(status="completed", result="successful")
        self.assertEqual(self.report("action_verify", plan)["state"], "verified")
        report = self.follow(plan, operation, "verified", "collect_diagnostics", [MOVIE_CHECK])
        self.assertEqual(report["target_id"], 22)
        self.assertEqual(report["scope"], {"tmdb_id": 88})
        self.assertEqual([r.path for r in self.radarr.requests if r.method == "POST"],
                         [acquisition.COMMAND])

    def test_unknown_followup_reconciles_exact_target_without_dispatch(self):
        operation = acquisition.MOVIE
        plan = self.propose(operation, acquisition.MOVIE_ARGS)
        self.approve(plan)
        job = self.report("action_execute", plan)["job_id"]
        self.radarr.jobs[job].update(id=job + 1, status="completed", result="successful")
        self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
        self.follow(plan, operation, "unknown", "reconcile", [MOVIE_CHECK])
        self.report("action_execute", plan, denied=True)
        self.assertEqual([r.path for r in self.radarr.requests if r.method == "POST"],
                         [acquisition.COMMAND])

    def test_stale_followup_requests_reassessment_without_dispatch(self):
        operation = acquisition.EPISODE
        plan = self.propose(operation, acquisition.EPISODE_ARGS)
        self.approve(plan)
        self.sonarr.episode.update(hasFile=True, episodeFileId=90)
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        self.follow(plan, operation, "stale", "reassess")
        self.assertTrue(all(r.method == "GET" for r in self.sonarr.requests))

    def test_forged_ids_and_extra_fields_do_not_touch_upstream(self):
        plan = self.propose(acquisition.EPISODE, acquisition.EPISODE_ARGS)
        before = self.requests()
        for arguments in (
            {}, {"plan_id": ""}, {"plan_id": True}, {"plan_id": acquisition.PRIVATE},
            {"plan_id": "f" * 32}, {**plan, "operation": acquisition.MOVIE},
            {**plan, "target_id": 22}, {**plan, "confirm": True},
        ):
            with self.subTest(arguments=arguments):
                self.report(FOLLOW, arguments, denied=True)
        self.assertEqual(self.requests(), before)
        self.follow(plan, acquisition.EPISODE, "pending", "local_review", [])
