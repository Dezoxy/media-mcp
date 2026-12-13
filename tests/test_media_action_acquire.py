"""Verify bounded acquisition plans and requests against synthetic Arr APIs."""

import json
import time

from action_support import ACTION_TOKEN
from actions_engine import ActionServer, ProviderResponse

EPISODE = "sonarr_search_episode"
SEASON = "sonarr_search_season"
MOVIE = "radarr_search_movie"
ADD_SERIES = "sonarr_add_series"
ADD_MOVIE = "radarr_add_movie"
EPISODE_ARGS = {"target_id": 12}
SEASON_ARGS = {"target_id": 8, "season": 3}
MOVIE_ARGS = {"target_id": 22}
SERIES_ADD_ARGS = {"target_id": 401}
MOVIE_ADD_ARGS = {"target_id": 402}
COMMAND = "/api/v3/command"
QUEUE = "/api/v3/queue/details"
SERIES = "/api/v3/series"
MOVIES = "/api/v3/movie"
EPISODES = "/api/v3/episode"
PRIVATE = "synthetic-arr-acquisition-private_17"
ROOT = "/private-synthetic-acquisitions"
PROFILE_ID = 31
ROOT_ID = 41


class AcquisitionProvider:
    def __init__(self, server, name):
        self.name = name
        self.key = f"synthetic-{name}-acquisition-key_17"
        fixture = server.mock_provider(self.respond)
        self.requests = fixture.requests
        self.settings = {
            "url": fixture.url, "api_key_file": server.secret_file(f"{name}.key", self.key),
            "quality_profile_id": PROFILE_ID, "root_folder_id": ROOT_ID,
        }
        self.episode = {
            "id": 12, "tvdbId": 991, "seriesId": 8, "seasonNumber": 3, "episodeNumber": 1,
            "monitored": True, "hasFile": False, "episodeFileId": 0,
            "airDateUtc": "2021-01-02T03:04:05Z", "title": PRIVATE,
        }
        self.episodes = [{**self.episode, "id": 13, "tvdbId": 992, "episodeNumber": 2}, self.episode]
        self.series = {
            "id": 8, "tvdbId": 71, "monitored": True,
            "seasons": [{"seasonNumber": 3, "monitored": True}],
        }
        self.movie = {
            "id": 22, "tmdbId": 88, "monitored": True, "hasFile": False, "movieFileId": 0,
            "isAvailable": True, "status": "released", "title": PRIVATE,
        }
        sonarr = name == "sonarr"
        self.resource = SERIES if sonarr else MOVIES
        self.external_key = "tvdbId" if sonarr else "tmdbId"
        self.external_id = 401 if sonarr else 402
        self.root = {"id": ROOT_ID, "path": f"{ROOT}/{name}", "accessible": True,
                     "unmappedFolders": [], "freeSpace": 5_000_000_000}
        self.candidate = {
            self.external_key: self.external_id, "title": PRIVATE, "year": 2021, "seriesType": "standard",
            "path": f"{ROOT}/untrusted", "qualityProfileId": 999,
        }
        self.added = []
        self.add_observation = {}
        self.queue = []
        self.jobs = {}

    def respond(self, request):
        if request.method == "POST" and request.path == COMMAND:
            body = request.json()
            job_id = 81 + len(self.jobs)
            job = {"id": job_id, "name": body["name"], "body": body, "status": "queued",
                   "result": "unknown", "message": PRIVATE}
            self.jobs[job_id] = job
            return ProviderResponse(201, job)
        if request.method == "POST" and request.path == self.resource:
            added = {
                **request.json(), "id": 61, "title": self.candidate["title"],
                "path": f"{self.root['path']}/item",
            }
            self.added.append({**added, **self.add_observation})
            return ProviderResponse(201, added)
        if request.method == "GET":
            data = self.read(request.path, request.query)
            return ProviderResponse(200, data) if data is not None else ProviderResponse(404, {})
        return ProviderResponse(405, {})

    def read(self, path, query):
        if path == "/api/v3/queue":
            kind = "Series" if self.name == "sonarr" else "Movie"
            if query == {"page": ["1"], "pageSize": ["100"], f"include{kind}": ["true"],
                         f"includeUnknown{kind}Items": ["true"]}:
                return {"records": self.queue, "totalRecords": len(self.queue)}
            return None
        if path == self.resource and query == {self.external_key: [str(self.external_id)]}:
            return self.added
        if self.name == "sonarr":
            if path == SERIES + "/lookup" and query == {"term": [f"tvdb:{self.external_id}"]}:
                return [self.candidate]
            if (path, query) == (EPISODES, {"seriesId": ["8"], "seasonNumber": ["3"]}):
                return self.episodes
            if path == EPISODES + "/12" and not query:
                return self.episode
            if path == SERIES + "/8" and not query:
                return self.series
            if path == QUEUE and query in (
                {"seriesId": ["8"], "includeEpisode": ["true"]}, {"episodeIds": ["12"]},
            ):
                return self.queue
        else:
            if path == MOVIES + "/lookup/tmdb" and query == {"tmdbId": [str(self.external_id)]}:
                return self.candidate
            if path == MOVIES + "/22" and not query:
                return self.movie
            if path == QUEUE and query == {"movieId": ["22"]}:
                return self.queue
        if not query:
            if path == f"/api/v3/qualityprofile/{PROFILE_ID}":
                return {"id": PROFILE_ID, "name": PRIVATE}
            if path == f"/api/v3/rootfolder/{ROOT_ID}":
                return self.root
            if path.startswith(COMMAND + "/"):
                return self.jobs.get(int(path.removeprefix(COMMAND + "/")))
        return None


class MediaActionAcquisition(ActionServer):
    def setUp(self):
        super().setUp()
        self.sonarr = AcquisitionProvider(self, "sonarr")
        self.radarr = AcquisitionProvider(self, "radarr")
        self.arr = (self.sonarr, self.radarr)
        self.ready_file = self.home / "ready.json"
        self.ready_file.write_text(json.dumps({
            "observed_at": int(time.time()), "playback_idle": True,
            "storage_healthy": True, "maintenance_clear": True,
        }), encoding="utf-8")
        self.ready_file.chmod(0o600)
        self.start('readiness_file = "ready.json"\n' + self.config(
            [EPISODE, SEASON, MOVIE, ADD_SERIES, ADD_MOVIE],
            **{arr.name: arr.settings for arr in self.arr},
        ))

    def assert_redacted(self, wire):
        for marker in (PRIVATE, ROOT, ACTION_TOKEN, str(self.home)):
            self.assertNotIn(marker, wire)
        for arr in self.arr:
            self.assertNotIn(arr.key, wire)
            self.assertNotIn(arr.settings["url"], wire)

    def report(self, name, arguments, *, denied=False):
        result = self.call(name, arguments)
        self.assert_redacted(json.dumps(result))
        self.assertEqual(bool(result.get("isError")), denied, result)
        return result["structuredContent"]

    def approve(self, name, arguments):
        plan = self.report(name, arguments)
        self.assertEqual(plan["state"], "pending")
        code, terminal = self.local("approve", plan["plan_id"])
        self.assertEqual(code, 0, terminal)
        self.assertIn(name, terminal)
        self.assert_redacted(terminal)
        return {"plan_id": plan["plan_id"]}

    def assert_writes(self, arr, *expected):
        writes = [r for r in arr.requests if r.method != "GET"]
        self.assertEqual([(r.method, r.path, r.query, r.json()) for r in writes],
                         [("POST", path, {}, payload) for path, payload in expected])
        for request in arr.requests:
            self.assertEqual(request.headers.get("x-api-key"), arr.key)
            self.assertNotIn("authorization", request.headers)

    def test_scoped_searches_verify_completed_jobs_without_claiming_an_acquisition(self):
        episode = {"name": "EpisodeSearch", "episodeIds": [12]}
        season = {"name": "SeasonSearch", "seriesId": 8, "seasonNumber": 3}
        movie = {"name": "MoviesSearch", "movieIds": [22]}
        for name, args, arr in ((EPISODE, EPISODE_ARGS, self.sonarr),
                                (SEASON, SEASON_ARGS, self.sonarr),
                                (MOVIE, MOVIE_ARGS, self.radarr)):
            with self.subTest(operation=name):
                plan = self.approve(name, args)
                submitted = self.report("action_execute", plan)
                self.assertEqual(submitted["state"], "accepted")
                job_id = submitted["job_id"]
                arr.jobs[job_id]["status"] = "started"
                self.assertEqual(self.report("action_verify", plan)["state"], "running")
                arr.jobs[job_id].update(status="completed", result="successful")
                verified = self.report("action_verify", plan)
                self.assertEqual(verified["state"], "verified")
                self.assertEqual(verified["result"], "search_completed_no_acquisition_observed")
                polls = [r for r in arr.requests if r.path == f"{COMMAND}/{job_id}"]
                self.assertEqual([(r.method, r.query) for r in polls], [("GET", {}), ("GET", {})])
        self.assert_writes(self.sonarr, (COMMAND, episode), (COMMAND, season))
        self.assert_writes(self.radarr, (COMMAND, movie))

    def test_search_rejects_queued_existing_unmonitored_or_unreleased_targets(self):
        for tool, args, record, changes in (
            (EPISODE, EPISODE_ARGS, self.sonarr.episode, {"hasFile": True, "episodeFileId": 9}),
            (EPISODE, EPISODE_ARGS, self.sonarr.episode, {"episodeFileId": 9}),
            (EPISODE, EPISODE_ARGS, self.sonarr.episode, {"monitored": False}),
            (EPISODE, EPISODE_ARGS, self.sonarr.episode, {"airDateUtc": "2099-01-01T00:00:00Z"}),
            (EPISODE, EPISODE_ARGS, self.sonarr.series, {"monitored": False}),
            (MOVIE, MOVIE_ARGS, self.radarr.movie, {"isAvailable": False}),
            (MOVIE, MOVIE_ARGS, self.radarr.movie, {"status": "inCinemas"}),
            (MOVIE, MOVIE_ARGS, self.radarr.movie, {"hasFile": True, "movieFileId": 9}),
        ):
            with self.subTest(tool=tool, changes=changes):
                original = record.copy()
                record.update(changes)
                try:
                    self.report(tool, args, denied=True)
                finally:
                    record.update(original)
        self.sonarr.queue = [{"seriesId": 8, "episodeId": 13, "seasonNumber": 3}]
        self.radarr.queue = [{"movieId": 22}]
        for tool, args in ((EPISODE, EPISODE_ARGS), (SEASON, SEASON_ARGS), (MOVIE, MOVIE_ARGS)):
            self.report(tool, args, denied=True)
        self.assert_writes(self.sonarr)
        self.assert_writes(self.radarr)

    def test_season_does_not_dispatch_ineligible_or_ambiguous_rosters(self):
        episodes = self.sonarr.episodes
        oversize = [{**self.sonarr.episode, "id": 100 + n, "tvdbId": 1000 + n,
                     "episodeNumber": n} for n in range(1, 102)]
        for roster in (
            [episodes[0], episodes[0]],
            [{**episodes[0], "seasonNumber": 4}, episodes[1]],
            [{**episodes[0], "monitored": False}, episodes[1]],
            [{**episodes[0], "hasFile": True, "episodeFileId": 9}, episodes[1]],
            oversize,
        ):
            with self.subTest(roster_size=len(roster), first_id=roster[0]["id"]):
                self.sonarr.episodes = roster
                self.report(SEASON, SEASON_ARGS, denied=True)
        self.assert_writes(self.sonarr)

    def test_approval_is_rechecked_against_queue_roster_and_configured_root(self):
        plan = self.approve(EPISODE, EPISODE_ARGS)
        self.sonarr.queue = [{"seriesId": 8, "episodeId": 12, "seasonNumber": 3}]
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        self.sonarr.queue = []
        plan = self.approve(SEASON, SEASON_ARGS)
        self.sonarr.episodes[0]["tvdbId"] += 1
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        plan = self.approve(ADD_MOVIE, MOVIE_ADD_ARGS)
        self.radarr.root["path"] = f"{ROOT}/changed"
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        self.assert_writes(self.sonarr)
        self.assert_writes(self.radarr)

    def test_search_job_cannot_switch_id_or_target_scope(self):
        for tool, args, arr in ((SEASON, SEASON_ARGS, self.sonarr),
                                (MOVIE, MOVIE_ARGS, self.radarr)):
            with self.subTest(tool=tool):
                plan = self.approve(tool, args)
                job_id = self.report("action_execute", plan)["job_id"]
                job = arr.jobs[job_id]
                job.update(status="completed", result="successful")
                if arr is self.sonarr:
                    job["body"]["seasonNumber"] = 4
                else:
                    job["id"] += 1
                self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
                self.assertEqual(arr.requests[-1].path, f"{COMMAND}/{job_id}")
                self.assertEqual(len([r for r in arr.requests if r.method == "POST"]), 1)

    def test_add_requires_confirmed_series_type_and_unambiguous_root_and_queue(self):
        for kind in (None, "daily", "anime"):
            self.sonarr.candidate["seriesType"] = kind
            self.report(ADD_SERIES, SERIES_ADD_ARGS, denied=True)
        self.sonarr.candidate["seriesType"] = "standard"
        for arr, tool, args in ((self.sonarr, ADD_SERIES, SERIES_ADD_ARGS),
                                (self.radarr, ADD_MOVIE, MOVIE_ADD_ARGS)):
            arr.root["unmappedFolders"] = [{"name": PRIVATE}]
            self.report(tool, args, denied=True)
            arr.root["unmappedFolders"] = []
            arr.queue = [{"title": PRIVATE}]
            self.report(tool, args, denied=True)
            arr.queue = []
            plan = self.approve(tool, args)
            if arr is self.sonarr:
                arr.candidate["seriesType"] = "daily"
            else:
                arr.queue = [{"movieId": 64, "movie": {"id": 64, "tmdbId": arr.external_id}}]
            self.assertEqual(self.report("action_execute", plan)["state"], "stale")
            self.assert_writes(arr)

    def test_single_add_uses_configured_root_and_profile_without_explicit_search(self):
        for tool, args, arr in ((ADD_SERIES, SERIES_ADD_ARGS, self.sonarr),
                                (ADD_MOVIE, MOVIE_ADD_ARGS, self.radarr)):
            with self.subTest(tool=tool):
                plan = self.approve(tool, args)
                submitted = self.report("action_execute", plan)
                self.assertIn(submitted["state"], {"accepted", "verified"})
                self.assertEqual(submitted["job_id"], 61)
                self.assertEqual(self.report("action_verify", plan)["state"], "verified")
                fields = {
                    arr.external_key: arr.external_id, "rootFolderPath": arr.root["path"],
                    "qualityProfileId": PROFILE_ID, "monitored": True, "tags": [],
                }
                if arr is self.sonarr:
                    fields.update(
                        title=PRIVATE, seriesType="standard", seasonFolder=True, monitorNewItems="all",
                        addOptions={"monitor": "all", "searchForMissingEpisodes": False,
                                    "searchForCutoffUnmetEpisodes": False},
                    )
                else:
                    fields.update(minimumAvailability="released",
                                  addOptions={"monitor": "movieOnly", "searchForMovie": False})
                self.assert_writes(arr, (arr.resource, fields))
                self.report(tool, args, denied=True)
        self.assert_redacted(self.journal.read_bytes().decode(errors="ignore"))

    def test_add_receipt_cannot_verify_a_different_record_or_root(self):
        arr = self.radarr
        arr.add_observation = {"id": 62, "path": f"{ROOT}/untrusted/item"}
        plan = self.approve(ADD_MOVIE, MOVIE_ADD_ARGS)
        submitted = self.report("action_execute", plan)
        self.assertEqual(submitted["state"], "accepted")
        self.assertEqual(submitted["job_id"], 61)
        observed = arr.added[0]
        self.assertEqual(self.report("action_verify", plan)["state"], "accepted")
        observed["id"] = 61
        self.assertEqual(self.report("action_verify", plan)["state"], "accepted")
        prior = arr.root["path"]
        arr.root["path"] = f"{ROOT}/unexpected"
        observed.update(rootFolderPath=arr.root["path"], path=f"{arr.root['path']}/item")
        self.assertEqual(self.report("action_verify", plan)["state"], "accepted")
        arr.root["path"] = observed["rootFolderPath"] = prior
        observed["path"] = f"{arr.root['path']}/item"
        self.assertEqual(self.report("action_verify", plan)["state"], "verified")
        self.assertEqual([r.path for r in arr.requests if r.method == "POST"], [arr.resource])

    def test_all_acquisitions_require_readiness_and_reject_client_overrides(self):
        tools = ((EPISODE, EPISODE_ARGS), (SEASON, SEASON_ARGS), (MOVIE, MOVIE_ARGS),
                 (ADD_SERIES, SERIES_ADD_ARGS), (ADD_MOVIE, MOVIE_ADD_ARGS))
        for tool, args in tools:
            with self.subTest(tool=tool, reason="extra field"):
                self.report(tool, {**args, "rootFolderPath": ROOT}, denied=True)
        self.ready_file.unlink()
        for tool, args in tools:
            with self.subTest(tool=tool, reason="missing readiness"):
                self.report(tool, args, denied=True)
        for arr in self.arr:
            self.assertEqual(arr.requests, [])
