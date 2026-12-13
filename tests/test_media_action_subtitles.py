"""Verify metered Bazarr search and narrow Lingarr cancellation with local fixtures."""

import json
import time

from action_support import ACTION_TOKEN
from actions_engine import ActionServer, ProviderResponse

SEARCH_MOVIE = "bazarr_search_movie_subtitles"
SEARCH_EPISODE = "bazarr_search_episode_subtitles"
CANCEL = "lingarr_cancel_translation"
MOVIE_ARGS = {"target_id": 12}
EPISODE_ARGS = {"target_id": 13}
CANCEL_ARGS = {"target_id": 31}
MOVIE_PATH = "/api/movies"
EPISODE_PATH = "/api/episodes"
SERIES_PATH = "/api/series"
PROVIDERS = "/api/providers"
PAID_MOVIE = "/api/providers/movies"
PAID_EPISODE = "/api/providers/episodes"
TRANSLATIONS = "/api/TranslationRequest"
LIST = TRANSLATIONS + "/requests"
DETAIL = TRANSLATIONS + "/31"
CANCEL_PATH = TRANSLATIONS + "/cancel"
LIST_QUERY = {"orderBy": ["CreatedAt"], "ascending": ["true"],
              "pageNumber": ["1"], "pageSize": ["50"]}
BAZARR_KEY = "synthetic-bazarr-write-key_19"
LINGARR_KEY = "synthetic-lingarr-write-key_19"
PRIVATE_TITLE = "synthetic-subtitle-private-title_19"
PRIVATE_PROVIDER = "synthetic-private-provider_19"
PRIVATE_CANDIDATE = "synthetic-private-candidate_19"
PRIVATE_URL = "https://synthetic-private-subtitle.invalid/candidate"
PRIVATE_VIDEO = "/synthetic-private-media/video.mkv"
PRIVATE_PATH = "/synthetic-private-media/video.en.srt"


class MediaActionSubtitles(ActionServer):
    def setUp(self):
        super().setUp()
        self.bazarr_routes = {
            MOVIE_PATH: ProviderResponse(200, {"data": [
                {"radarrId": 12, "profileId": 5, "path": PRIVATE_VIDEO, "title": PRIVATE_TITLE,
                 "imdbId": "tt0111161", "year": 2021},
            ]}),
            EPISODE_PATH: ProviderResponse(200, {"data": [
                {"sonarrEpisodeId": 13, "sonarrSeriesId": 4, "season": 1, "episode": 2,
                 "path": PRIVATE_VIDEO, "title": PRIVATE_TITLE},
            ]}),
            SERIES_PATH: ProviderResponse(200, {"data": [
                {"sonarrSeriesId": 4, "tvdbId": 6, "profileId": 5},
            ]}),
            PROVIDERS: ProviderResponse(200, {"data": [
                {"name": PRIVATE_PROVIDER, "status": "Good"},
            ]}),
            PAID_MOVIE: ProviderResponse(200, {"data": [
                {"provider": PRIVATE_PROVIDER, "subtitle": PRIVATE_CANDIDATE, "language": "en",
                 "url": PRIVATE_URL},
            ]}),
            PAID_EPISODE: ProviderResponse(200, {"data": []}),
        }
        self.bazarr_query = {
            MOVIE_PATH: {"radarrid[]": ["12"]}, EPISODE_PATH: {"episodeid[]": ["13"]},
            SERIES_PATH: {"seriesid[]": ["4"]}, PROVIDERS: {},
            PAID_MOVIE: {"radarrid": ["12"]}, PAID_EPISODE: {"episodeid": ["13"]},
        }
        self.translation = {
            "id": 31, "mediaId": 7, "mediaType": "Movie", "status": "Pending", "jobId": "22",
            "createdAt": "2026-01-02T03:04:05.000Z", "title": PRIVATE_TITLE,
            "sourceLanguage": "en", "targetLanguage": "hu", "subtitleToTranslate": PRIVATE_PATH,
            "stackTrace": PRIVATE_CANDIDATE,
        }
        self.translation_rows = [{**self.translation, "jobType": "Translation"}]
        self.cancel_response = ProviderResponse(200, PRIVATE_TITLE.encode())
        self.bazarr = self.mock_provider(self.respond_bazarr)
        self.lingarr = self.mock_provider(self.respond_lingarr)
        self.ready_file = self.home / "ready.json"
        self.ready_file.write_text(json.dumps({
            "observed_at": int(time.time()), "playback_idle": True,
            "storage_healthy": True, "maintenance_clear": True,
        }), encoding="utf-8")
        self.ready_file.chmod(0o600)
        self.start('readiness_file = "ready.json"\n' + self.config(
            [SEARCH_MOVIE, SEARCH_EPISODE, CANCEL],
            bazarr={"url": self.bazarr.url, "api_key_file": self.secret_file("bazarr.key", BAZARR_KEY)},
            lingarr={"url": self.lingarr.url, "api_key_file": self.secret_file("lingarr.key", LINGARR_KEY)},
        ))

    def respond_bazarr(self, request):
        if request.headers.get("x-api-key") != BAZARR_KEY:
            return ProviderResponse(401, {})
        if request.method == "GET" and request.query == self.bazarr_query.get(request.path):
            return self.bazarr_routes[request.path]
        return ProviderResponse(404, {"message": PRIVATE_PATH})

    def respond_lingarr(self, request):
        if request.headers.get("x-api-key") != LINGARR_KEY:
            return ProviderResponse(401, {})
        if (request.method, request.path, request.query) == ("GET", LIST, LIST_QUERY):
            return ProviderResponse(200, {"items": self.translation_rows, "pageSize": 50,
                                          "pageNumber": 1, "totalCount": len(self.translation_rows)})
        if (request.method, request.path, request.query) == ("GET", DETAIL, {}):
            return ProviderResponse(200, self.translation)
        if (request.method, request.path, request.query) == ("POST", CANCEL_PATH, {}):
            return self.cancel_response
        return ProviderResponse(404, {"message": PRIVATE_PATH})

    def assert_redacted(self, wire):
        for marker in (PRIVATE_TITLE, PRIVATE_PROVIDER, PRIVATE_CANDIDATE, PRIVATE_PATH, PRIVATE_VIDEO,
                       PRIVATE_URL, ACTION_TOKEN, BAZARR_KEY, LINGARR_KEY, self.bazarr.url,
                       self.lingarr.url, str(self.home)):
            self.assertNotIn(marker, wire)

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

    def paid_searches(self):
        return [r for r in self.bazarr.requests if r.path in (PAID_MOVIE, PAID_EPISODE)]

    def cancellation_posts(self):
        return [r for r in self.lingarr.requests if r.method != "GET"]

    def test_bazarr_preview_is_free_and_search_runs_once_after_local_approval(self):
        ordered = (
            (SEARCH_MOVIE, MOVIE_ARGS, [MOVIE_PATH, PROVIDERS], PAID_MOVIE,
             "subtitle_search_candidates_found"),
            (SEARCH_EPISODE, EPISODE_ARGS, [EPISODE_PATH, SERIES_PATH, PROVIDERS], PAID_EPISODE,
             "subtitle_search_no_candidates"),
        )
        for tool, args, preflight, paid_path, outcome in ordered:
            with self.subTest(tool=tool):
                start = len(self.bazarr.requests)
                plan = self.approve(tool, args)
                self.assertEqual([r.path for r in self.bazarr.requests[start:]], preflight)
                submitted = self.report("action_execute", plan)
                self.assertEqual((submitted["state"], submitted["result"]), ("verified", outcome))
                self.assertIsNone(submitted.get("job_id"))
                self.assertEqual(self.report("action_verify", plan)["state"], "verified")
                self.report("action_execute", plan, denied=True)
                self.assertEqual([r.path for r in self.bazarr.requests[start:]],
                                 preflight * 2 + [paid_path])
        for request in self.bazarr.requests:
            self.assertEqual(request.method, "GET")
            self.assertEqual(request.query, self.bazarr_query[request.path])
            self.assertEqual(request.headers.get("x-api-key"), BAZARR_KEY)
            self.assertEqual(request.body, b"")
        self.assert_redacted(self.journal.read_bytes().decode(errors="ignore"))

    def test_bazarr_ambiguous_search_results_have_no_retry_or_reconciliation_get(self):
        for tool, args, route, broken in (
            (SEARCH_MOVIE, MOVIE_ARGS, PAID_MOVIE, ProviderResponse(503, PRIVATE_CANDIDATE)),
            (SEARCH_EPISODE, EPISODE_ARGS, PAID_EPISODE,
             ProviderResponse(200, {"data": [{"provider": PRIVATE_PROVIDER}]})),
        ):
            with self.subTest(tool=tool):
                plan = self.approve(tool, args)
                self.bazarr_routes[route] = broken
                self.assertEqual(self.report("action_execute", plan)["state"], "unknown")
                calls = len(self.bazarr.requests)
                self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
                self.report("action_execute", plan, denied=True)
                self.assertEqual(len(self.bazarr.requests), calls)
        self.assertEqual([r.path for r in self.paid_searches()], [PAID_MOVIE, PAID_EPISODE])

    def test_bazarr_denies_wrong_ambiguous_and_unhealthy_evidence_without_paid_get(self):
        item = self.bazarr_routes[MOVIE_PATH].payload["data"][0]
        original = self.bazarr_routes.copy()
        for tool, args, route, data in (
            (SEARCH_MOVIE, MOVIE_ARGS, MOVIE_PATH, [{**item, "radarrId": 14}]),
            (SEARCH_MOVIE, MOVIE_ARGS, MOVIE_PATH, [item, item]),
            (SEARCH_MOVIE, MOVIE_ARGS, MOVIE_PATH, [{**item, "profileId": 0}]),
            (SEARCH_EPISODE, EPISODE_ARGS, SERIES_PATH, [{"sonarrSeriesId": 5}]),
            (SEARCH_MOVIE, MOVIE_ARGS, PROVIDERS, [{"name": PRIVATE_PROVIDER, "status": "Error"}]),
            (SEARCH_MOVIE, MOVIE_ARGS, PROVIDERS, {"broken": PRIVATE_PROVIDER}),
        ):
            with self.subTest(tool=tool, route=route, data=data):
                self.bazarr_routes[route] = ProviderResponse(200, {"data": data})
                self.report(tool, args, denied=True)
                self.bazarr_routes[route] = original[route]
        self.assertEqual(self.paid_searches(), [])

    def test_bazarr_rechecks_private_path_and_readiness_before_paid_get(self):
        movie_plan = self.approve(SEARCH_MOVIE, MOVIE_ARGS)
        episode_plan = self.approve(SEARCH_EPISODE, EPISODE_ARGS)
        self.bazarr_routes[MOVIE_PATH].payload["data"][0]["path"] = PRIVATE_VIDEO + ".changed"
        self.assertEqual(self.report("action_execute", movie_plan)["state"], "stale")
        self.ready_file.unlink()
        self.assertEqual(self.report("action_execute", episode_plan)["state"], "stale")
        self.report(SEARCH_MOVIE, MOVIE_ARGS, denied=True)
        self.assertEqual(self.paid_searches(), [])

    def test_lingarr_cancel_ack_is_verified_only_by_matching_cancelled_readback(self):
        self.ready_file.unlink()
        plan = self.approve(CANCEL, CANCEL_ARGS)
        self.assertEqual([(r.path, r.query) for r in self.lingarr.requests],
                         [(LIST, LIST_QUERY), (DETAIL, {})])
        submitted = self.report("action_execute", plan)
        self.assertEqual(submitted["state"], "accepted")
        self.assertIsNone(submitted.get("job_id"))

        cancelled = {"status": "Cancelled", "completedAt": "2026-01-02T03:04:06.000Z"}
        self.translation_rows[0].update(cancelled)
        self.assertEqual(self.report("action_verify", plan)["state"], "accepted")
        self.translation.update(cancelled, translatedSubtitle=PRIVATE_PATH)
        self.assertEqual(self.report("action_verify", plan)["state"], "accepted")
        self.translation.update(translatedSubtitle=None)
        verified = self.report("action_verify", plan)
        self.assertEqual((verified["state"], verified["result"]),
                         ("verified", "translation_cancelled_status_observed"))
        self.report("action_execute", plan, denied=True)

        post, = self.cancellation_posts()
        self.assertEqual((post.method, post.path, post.query), ("POST", CANCEL_PATH, {}))
        self.assertEqual(post.json(), {
            "id": 31, "title": PRIVATE_TITLE, "sourceLanguage": "en", "targetLanguage": "hu",
            "mediaType": "Movie", "status": "Pending",
        })
        for request in self.lingarr.requests:
            self.assertEqual(request.headers.get("x-api-key"), LINGARR_KEY)
            self.assertNotIn("authorization", request.headers)
        self.assert_redacted(self.journal.read_bytes().decode(errors="ignore"))

    def test_lingarr_requires_exact_recent_pending_file_translation_evidence(self):
        row = self.translation_rows[0]
        for override in (
            {"jobType": "Proofread"}, {"status": "InProgress"}, {"id": 32},
            {"jobId": None}, {"targetLanguage": "de"}, {"subtitleToTranslate": None},
            {"translatedSubtitle": PRIVATE_PATH}, {"completedAt": "2026-01-02T03:04:06Z"},
        ):
            with self.subTest(override=override):
                self.translation_rows = [{**row, **override}]
                self.report(CANCEL, CANCEL_ARGS, denied=True)
        self.translation_rows = [row, row.copy()]
        self.report(CANCEL, CANCEL_ARGS, denied=True)
        self.assertEqual(self.cancellation_posts(), [])

    def test_lingarr_accepts_explicit_nulls_only_with_positive_pending_evidence(self):
        for row in (self.translation_rows[0], self.translation):
            row.update(completedAt=None, translatedSubtitle=None)
        self.translation.pop("status")
        self.report(CANCEL, CANCEL_ARGS, denied=True)
        self.translation["status"] = "Pending"
        self.assertEqual(self.report(CANCEL, CANCEL_ARGS)["state"], "pending")
        self.assertEqual(self.cancellation_posts(), [])

    def test_lingarr_rechecks_status_and_identity_before_submission(self):
        plan = self.approve(CANCEL, CANCEL_ARGS)
        self.translation["status"] = "InProgress"
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        self.translation["status"] = "Pending"
        plan = self.approve(CANCEL, CANCEL_ARGS)
        self.translation["jobId"] = self.translation_rows[0]["jobId"] = "23"
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        self.assertEqual(self.cancellation_posts(), [])

    def test_no_download_retry_or_argument_overrides_can_call_a_provider(self):
        names = {tool["name"] for tool in self.request("tools/list", {})["tools"]}
        for name in ("bazarr_download_subtitles", "lingarr_retry_translation",
                     "lingarr_start_translation"):
            self.assertNotIn(name, names)
            response = self.exchange("tools/call", {"name": name, "arguments": MOVIE_ARGS})
            self.assertIn("error", response)
            self.assert_redacted(json.dumps(response))
        self.report(SEARCH_MOVIE, {**MOVIE_ARGS, "provider": PRIVATE_PROVIDER}, denied=True)
        self.report(CANCEL, {**CANCEL_ARGS, "subtitleToTranslate": PRIVATE_PATH}, denied=True)
        self.assertEqual(self.bazarr.requests, [])
        self.assertEqual(self.lingarr.requests, [])
