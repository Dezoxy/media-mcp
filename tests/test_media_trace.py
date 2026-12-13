"""Verify cross-service trace joins over stdio with synthetic media metadata."""

import json
from urllib.parse import urlencode

from test_integrations import MediaMcpProcess, PRIVATE, PRIVATE_EMAIL, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG
from test_media_arr import RADARR_QUEUE, SONARR_QUEUE, page
from test_media_requests import FIRST_PAGE as SEERR_REQUESTS, request_page

MOVIE_ARGUMENTS = {"tmdb_id": 520}
EPISODE_ARGUMENTS = {"tvdb_id": 420, "season": 0, "episode": 3}
MOVIE_LOOKUP = "/api/v3/movie?tmdbId=520"
SERIES_LOOKUP = "/api/v3/series?tvdbId=420"
EPISODE_LOOKUP = "/api/v3/episode?seriesId=71&seasonNumber=0"
IMPORT_PREFIX = "/api/v3/history?page=1&pageSize=10&sortKey=date&sortDirection=descending"
MOVIE_IMPORT = f"{IMPORT_PREFIX}&movieIds=141&eventType=3"
EPISODE_IMPORT = f"{IMPORT_PREFIX}&episodeId=110&eventType=3"
BAZARR_MOVIE = "/api/movies?radarrid%5B%5D=141&length=10"
PLEX_PAGE = "&X-Plex-Container-Start=0&X-Plex-Container-Size=10&includeGuids=1"
PLEX_EPISODE = f"/library/all?type=4&show.id=71&season.index=0&episode.index=3{PLEX_PAGE}"
PLEX_SESSIONS = "/status/sessions"
TAUTULLI_HISTORY = "/api/v2?cmd=get_history&length=10"
TAUTULLI_SERVER = "/api/v2?cmd=get_server_identity"
SERVER_ID = "synthetic-plex-instance"
MOVIE_GUID = "plex://movie/fixture"
FLODNI_SESSIONS = "/api/sessions?limit=25"
IMPORT_PATH = "/private/fixture.mkv"
SESSION_PATH = "movies/fixture.mkv"
DOWNLOAD_ID = "abcdef0123" * 4
DATE = "2026-01-02T03:04:05Z"
MOVIE = {
    "id": 141, "tmdbId": 520, "imdbId": "tt0000520", "title": "Synthetic Movie", "hasFile": True,
    "movieFile": {"id": 815, "path": IMPORT_PATH},
}
SERIES = {"id": 71, "tvdbId": 420, "title": "Synthetic Series", "monitored": True}
EPISODE = {
    "id": 110, "seriesId": 71, "tvdbId": 431, "seasonNumber": 0, "episodeNumber": 3,
    "title": "Synthetic Special", "hasFile": True, "episodeFileId": 816,
}


def plex_search(media_type, title):
    return f"/library/all?{urlencode([('type', media_type), ('title', title)])}{PLEX_PAGE}"


def plex_metadata(*rows):
    return {"MediaContainer": {"offset": 0, "size": len(rows), "totalSize": len(rows), "Metadata": rows}}


class MediaTrace(MediaMcpProcess):
    def setUp(self):
        super().setUp()
        self.environment = {}
        self.sources = {}

    def source(self, name, routes, header="X-Api-Key"):
        token = f"synthetic-trace-{name}-token"
        credential = f"Bearer {token}" if header == "Authorization" else token
        url, calls, denied = self.upstream(routes, header=header, credential=credential)
        prefix = name.upper()
        self.environment.update({f"{prefix}_URL": url, f"{prefix}_TOKEN": token})
        self.sources[name] = (calls, (
            credential if header == "X-Api-Key" else None,
            credential if header == "Authorization" else None,
            credential if header == "X-Plex-Token" else None,
        ))
        return denied

    def assert_only_calls(self, name, *paths):
        calls, credentials = self.sources[name]
        self.assertCountEqual(calls, [("GET", path, *credentials) for path in paths])

    def assert_safe(self, response):
        wire = json.dumps(response)
        for marker in (
            PRIVATE, PRIVATE_FILE, PRIVATE_EMAIL, PRIVATE_IP, PRIVATE_LOG, "fixture.mkv", "unrelated.mkv",
            DOWNLOAD_ID, DOWNLOAD_ID.upper(), SERVER_ID, MOVIE_GUID, *self.environment.values(),
        ):
            self.assertNotIn(marker, wire)

    def trace(self, kind, arguments):
        result = self.call(f"media_trace_{kind}", arguments)
        self.assert_safe(result)
        self.assertFalse(result.get("isError"), result)
        report = result["structuredContent"]
        self.assertEqual(report["kind"], kind)
        return report

    def evidence(self, report, section):
        self.assertEqual(report[section]["status"], "ok", report[section])
        return report[section]["data"]

    def test_movie_trace_uses_exact_ids_and_correlates_import_without_leaking_identity(self):
        self.source("radarr", {
            MOVIE_LOOKUP: [MOVIE],
            RADARR_QUEUE: page(
                {"id": 95, "movieId": 142, "movie": {**MOVIE, "id": 142}, "status": "queued"},
                {"id": 96, "movieId": 141, "movie": MOVIE, "status": "completed", "errorMessage": PRIVATE_LOG},
            ),
            MOVIE_IMPORT: page({
                "eventType": "downloadFolderImported", "movieId": 141,
                "downloadId": DOWNLOAD_ID.upper(), "date": DATE,
                "data": {"fileId": "815", "droppedPath": IMPORT_PATH},
            }),
        })
        request = {
            "id": 16, "status": 1, "type": "movie", "is4k": False,
            "media": {"tmdbId": 520, "mediaType": "movie"},
            "requestedBy": {"email": PRIVATE_EMAIL},
        }
        self.source("seerr", {
            SEERR_REQUESTS: request_page(
                {**request, "id": 15, "media": {**request["media"], "tmdbId": 521}},
                request, page=1, total=2, pages=1,
            ),
        })
        self.source("bazarr", {BAZARR_MOVIE: {"data": [{
            "radarrId": 141, "imdbId": "tt0000520", "title": "Synthetic Movie", "path": IMPORT_PATH, "subtitles": [],
            "missing_subtitles": [{"code2": "hu", "code3": "hun", "forced": False, "hi": True}],
        }], "total": 1}})
        match = {
            "type": "movie", "ratingKey": "42", "title": "Synthetic Movie",
            "guid": MOVIE_GUID, "Guid": [{"id": "tmdb://520"}],
        }
        decoy = {**match, "ratingKey": "43", "Guid": [{"id": "tmdb://521"}]}
        movie_search = plex_search("1", MOVIE["title"])
        self.source("plex", {
            "/": {"MediaContainer": {"machineIdentifier": SERVER_ID}},
            movie_search: plex_metadata(decoy, match),
            PLEX_SESSIONS: plex_metadata(decoy, match),
        }, "X-Plex-Token")
        self.source("tautulli", {
            TAUTULLI_SERVER: {"response": {"result": "success", "data": {"machine_identifier": SERVER_ID}}},
            TAUTULLI_HISTORY: {"response": {"result": "success", "data": {
            "recordsFiltered": 2, "data": [
                {"rating_key": "43", "media_type": "movie", "title": "Synthetic Movie", "ip_address": PRIVATE_IP},
                {"rating_key": "42", "media_type": "movie", "guid": MOVIE_GUID, "ip_address": PRIVATE_IP},
            ],
        }}}})
        session = {
            "path": SESSION_PATH, "hash": DOWNLOAD_ID, "file_index": 1,
            "confirmed": True, "failed_reads": 1, "outcome": "served",
        }
        self.source("flodni", {FLODNI_SESSIONS: {
            "open": [session], "closed": [
                {**session, "path": "movies/unrelated.mkv", "file_index": 2, "failed_reads": 99, "outcome": "dead_swarm"},
            ],
        }}, "Authorization")
        self.start(self.environment)
        report = self.trace("movie", MOVIE_ARGUMENTS)
        self.assertFalse(report["partial"], report)
        self.assertEqual(self.evidence(report, "library")["movie_id"], 141)
        self.assertEqual([row["queue_id"] for row in self.evidence(report, "queue")["items"]], [96])
        self.assertEqual([row["request_id"] for row in self.evidence(report, "requests")["items"]], [16])
        self.assertEqual(self.evidence(report, "subtitles")["missing"]["variants"][0]["code2"], "hu")
        imported = self.evidence(report, "import")
        self.assertEqual((imported["status"], imported["date"]), ("matched", DATE))
        correlated = self.evidence(report, "flodni_sessions")
        self.assertEqual(correlated["status"], "matched")
        for key, value in {
            "open": 1, "closed": 0, "confirmed": 1, "failed_reads": 1,
            "sessions_with_failed_reads": 1, "dead_swarm": 0,
        }.items():
            self.assertEqual(correlated[key], value)
        self.assertEqual(self.evidence(report, "plex")["rating_key"], 42)
        for section in ("plex_sessions", "tautulli_history"):
            self.assertEqual([row["rating_key"] for row in self.evidence(report, section)["items"]], [42])
        self.assertEqual(report["service_metrics"]["status"], "disabled")
        self.assert_only_calls("radarr", MOVIE_LOOKUP, RADARR_QUEUE, MOVIE_IMPORT)
        self.assert_only_calls("seerr", SEERR_REQUESTS)
        self.assert_only_calls("bazarr", BAZARR_MOVIE)
        self.assert_only_calls("plex", movie_search, PLEX_SESSIONS, "/")
        self.assert_only_calls("tautulli", TAUTULLI_SERVER, TAUTULLI_HISTORY)
        self.assert_only_calls("flodni", FLODNI_SESSIONS)

    def test_unrelated_server_and_reused_rating_key_do_not_disclose_a_viewer(self):
        self.source("radarr", {MOVIE_LOOKUP: [MOVIE], RADARR_QUEUE: page(), MOVIE_IMPORT: page()})
        self.source("plex", {
            "/": {"MediaContainer": {"machineIdentifier": SERVER_ID}},
            plex_search("1", MOVIE["title"]): plex_metadata({
                "type": "movie", "ratingKey": "42", "guid": MOVIE_GUID, "Guid": [{"id": "tmdb://520"}],
            }),
            PLEX_SESSIONS: plex_metadata(),
        }, "X-Plex-Token")
        identity = {"machine_identifier": "unrelated-plex-instance"}
        self.source("tautulli", {
            TAUTULLI_SERVER: {"response": {"result": "success", "data": identity}},
            TAUTULLI_HISTORY: {"response": {"result": "success", "data": {
                "recordsFiltered": 1, "data": [{
                    "rating_key": "42", "media_type": "movie", "guid": "plex://movie/old",
                    "friendly_name": "Unrelated Viewer",
                }],
            }}},
        })
        self.start(self.environment)
        for monitored in ("unrelated-plex-instance", SERVER_ID):
            identity["machine_identifier"] = monitored
            report = self.trace("movie", MOVIE_ARGUMENTS)
            self.assertTrue(report["partial"])
            self.assertEqual(report["tautulli_history"], {"status": "identity_conflict"})
            self.assertNotIn("Unrelated Viewer", json.dumps(report))
            if monitored != SERVER_ID:
                self.assert_only_calls("tautulli", TAUTULLI_SERVER)
        self.assert_only_calls("tautulli", TAUTULLI_SERVER, TAUTULLI_SERVER, TAUTULLI_HISTORY)

    def test_conflicting_subtitles_or_duplicate_candidates_never_guess_from_a_title(self):
        self.source("radarr", {MOVIE_LOOKUP: [MOVIE], RADARR_QUEUE: page(), MOVIE_IMPORT: page()})
        self.source("bazarr", {BAZARR_MOVIE: {"data": [{
            "radarrId": 141, "imdbId": "tt0000621", "title": "Unrelated Movie",
            "subtitles": [], "missing_subtitles": [],
        }]}})
        match = {"type": "movie", "ratingKey": "42", "Guid": [{"id": "tmdb://520"}]}
        search = plex_search("1", MOVIE["title"])
        self.source("plex", {search: plex_metadata(match, {**match, "ratingKey": "43"})}, "X-Plex-Token")
        self.start(self.environment)
        report = self.trace("movie", MOVIE_ARGUMENTS)
        self.assertTrue(report["partial"])
        self.assertEqual(report["subtitles"], {"status": "identity_conflict"})
        self.assertEqual(report["plex"], {"status": "ambiguous"})
        self.assertNotIn("Unrelated Movie", json.dumps(report))
        self.assert_only_calls("plex", search)

    def test_requested_season_beyond_twenty_and_episode_identity(self):
        episode = {**EPISODE, "seasonNumber": 24}
        self.source("sonarr", {
            SERIES_LOOKUP: [SERIES], "/api/v3/episode?seriesId=71&seasonNumber=24": [episode],
            SONARR_QUEUE: page(), EPISODE_IMPORT: page(),
        })
        self.source("seerr", {SEERR_REQUESTS: request_page({
            "id": 56, "type": "tv", "status": 2, "media": {"tvdbId": 420},
            "seasons": [{"seasonNumber": n, "status": 2} for n in range(1, 25)],
        }, page=1, total=1, pages=1)})
        self.source("plex", {
            plex_search("2", SERIES["title"]): plex_metadata({
                "type": "show", "ratingKey": "71", "Guid": [{"id": "tvdb://420"}],
            }),
            PLEX_EPISODE.replace("season.index=0", "season.index=24"): plex_metadata({
                "type": "episode", "ratingKey": "810", "grandparentRatingKey": "71",
                "parentIndex": 24, "index": 3, "Guid": [{"id": "tvdb://431"}],
            }),
            PLEX_SESSIONS: plex_metadata(),
        }, "X-Plex-Token")
        subtitle_row = {
            "sonarrEpisodeId": 110, "sonarrSeriesId": 72, "season": 24, "episode": 3,
            "subtitles": [], "missing_subtitles": [],
        }
        show = {"sonarrSeriesId": 71, "tvdbId": 430, "path": PRIVATE_FILE}
        self.source("bazarr", {
            "/api/episodes?episodeid%5B%5D=110": {"data": [subtitle_row]},
            "/api/series?seriesid%5B%5D=71&length=1": {"data": [show], "total": 1},
        })
        self.start(self.environment)
        report = self.trace("episode", {**EPISODE_ARGUMENTS, "season": 24})
        request, = self.evidence(report, "requests")["items"]
        self.assertEqual(request["seasons"], [{"season_number": 24, "request_status": "approved"}])
        self.assertFalse(request["seasons_truncated"])
        self.assertEqual(self.evidence(report, "plex")["rating_key"], 810)
        self.assertEqual(report["subtitles"], {"status": "identity_conflict"})
        self.assert_only_calls("bazarr", "/api/episodes?episodeid%5B%5D=110")
        subtitle_row["sonarrSeriesId"] = 71
        report = self.trace("episode", {**EPISODE_ARGUMENTS, "season": 24})
        self.assertEqual(report["subtitles"], {"status": "identity_conflict"})
        show["tvdbId"] = 420
        report = self.trace("episode", {**EPISODE_ARGUMENTS, "season": 24})
        self.assertEqual(self.evidence(report, "subtitles")["sonarr_episode_id"], 110)

    def test_episode_guid_conflict_prevents_playback_joins(self):
        self.source("sonarr", {
            SERIES_LOOKUP: [SERIES], EPISODE_LOOKUP: [EPISODE],
            SONARR_QUEUE: page(), EPISODE_IMPORT: page(),
        })
        show_search = plex_search("2", SERIES["title"])
        self.source("plex", {
            show_search: plex_metadata({
                "type": "show", "ratingKey": "71", "title": SERIES["title"], "Guid": [{"id": "tvdb://420"}],
            }),
            PLEX_EPISODE: plex_metadata({
                "type": "episode", "ratingKey": "810", "grandparentRatingKey": "71",
                "parentIndex": 0, "index": 3, "Guid": [{"id": "tvdb://432"}],
            }),
        }, "X-Plex-Token")
        self.source("tautulli", {})
        self.start(self.environment)
        report = self.trace("episode", EPISODE_ARGUMENTS)
        self.assertTrue(report["partial"])
        self.assertEqual(self.evidence(report, "library")["episode_tvdb_id"], 431)
        self.assertEqual(report["plex"]["status"], "identity_conflict")
        self.assert_only_calls("sonarr", SERIES_LOOKUP, EPISODE_LOOKUP, SONARR_QUEUE, EPISODE_IMPORT)
        self.assert_only_calls("plex", show_search, PLEX_EPISODE)
        self.assert_only_calls("tautulli")

    def test_optional_provider_failure_keeps_verified_library_evidence(self):
        self.source("radarr", {MOVIE_LOOKUP: [MOVIE], RADARR_QUEUE: page(), MOVIE_IMPORT: page()})
        denied = self.source("seerr", {SEERR_REQUESTS: request_page(page=1, total=0, pages=0)})
        denied.add(SEERR_REQUESTS)
        self.start(self.environment)
        report = self.trace("movie", MOVIE_ARGUMENTS)
        self.assertTrue(report["partial"])
        self.assertEqual(self.evidence(report, "library")["tmdb_id"], 520)
        self.assertEqual(report["requests"]["status"], "unavailable")
        self.assert_only_calls("radarr", MOVIE_LOOKUP, RADARR_QUEUE, MOVIE_IMPORT)
        self.assert_only_calls("seerr", SEERR_REQUESTS)

    def test_missing_library_item_has_no_dependent_reads_and_disabled_tools_are_hidden(self):
        self.source("radarr", {MOVIE_LOOKUP: []})
        self.start(self.environment)
        found = {tool["name"]: tool for tool in self.request("tools/list", {})["tools"]}
        self.assertTrue(found["media_trace_movie"]["annotations"]["readOnlyHint"])
        self.assertFalse(found["media_trace_movie"]["annotations"]["destructiveHint"])
        self.assertNotIn("media_trace_episode", found)
        for tool, arguments in (
            ("media_trace_episode", EPISODE_ARGUMENTS),
            ("media_trace_movie", {"tmdb_id": 0}),
            ("media_trace_movie", {"tmdb_id": 2147483648}),
            ("media_trace_movie", {"tmdb_id": 4294967296}),
            ("media_trace_movie", {"tmdb_id": PRIVATE_FILE}),
            ("media_trace_movie", {**MOVIE_ARGUMENTS, "path": PRIVATE_FILE}),
        ):
            with self.subTest(tool=tool, arguments=arguments):
                result = self.exchange("tools/call", {"name": tool, "arguments": arguments})
                self.assertTrue("error" in result or result.get("result", {}).get("isError"))
                self.assert_safe(result)
        self.assert_only_calls("radarr")
        report = self.trace("movie", MOVIE_ARGUMENTS)
        self.assertFalse(self.evidence(report, "library")["found"])
        self.assertEqual(self.evidence(report, "library")["reason"], "movie_not_found")
        self.assertEqual(report["requests"]["status"], "disabled")
        self.assert_only_calls("radarr", MOVIE_LOOKUP)
