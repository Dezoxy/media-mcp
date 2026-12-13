"""Exercise the Arr tools over stdio against synthetic upstream APIs."""

import json

from test_integrations import MediaMcpProcess, PRIVATE, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG, TOOLS

SONARR_TOKEN = "fixture-sonarr-token"
RADARR_TOKEN = "fixture-radarr-token"
SONARR_TOOLS = {"sonarr_missing", "sonarr_queue", "sonarr_history", "sonarr_episode", "media_trace_episode"}
RADARR_TOOLS = {"radarr_missing", "radarr_queue", "radarr_history", "radarr_movie", "media_trace_movie"}
SONARR_MISSING = "/api/v3/wanted/missing?page=1&pageSize=10&includeSeries=true"
RADARR_MISSING = "/api/v3/wanted/missing?page=1&pageSize=10"
SONARR_QUEUE = "/api/v3/queue?page=1&pageSize=10&includeSeries=true&includeEpisode=true&includeUnknownSeriesItems=true"
RADARR_QUEUE = "/api/v3/queue?page=1&pageSize=10&includeMovie=true&includeUnknownMovieItems=true"
SONARR_HISTORY = "/api/v3/history?page=2&pageSize=10&sortKey=date&sortDirection=descending&includeSeries=true&includeEpisode=true"
RADARR_HISTORY = "/api/v3/history?page=1&pageSize=10&sortKey=date&sortDirection=descending&includeMovie=true"
SONARR_SERIES = "/api/v3/series?tvdbId=420"
SONARR_SEASON = "/api/v3/episode?seriesId=71&seasonNumber=0"
RADARR_MOVIE = "/api/v3/movie?tmdbId=520"
EPISODE_ARGUMENTS = {"tvdb_id": 420, "season": 0, "episode": 3}
MOVIE_ARGUMENTS = {"tmdb_id": 520}
PRIVATE_RELEASE = "Fixture.Private.Release.S00E03.1080p.mkv"
PRIVATE_MESSAGE = f"Synthetic upstream failure for {PRIVATE_FILE} from {PRIVATE_IP}"
DATE = "2026-01-02T03:04:05Z"
QUALITY = {"quality": {"id": 7, "name": "Bluray-1080p"}}


def page(*records, number=1, total=None):
    return {
        "page": number, "pageSize": 10,
        "totalRecords": len(records) if total is None else total, "records": list(records),
    }


class MediaArr(MediaMcpProcess):
    def setUp(self):
        super().setUp()
        self.series = {
            "id": 71, "tvdbId": 420, "title": "Synthetic Series",
            "monitored": True, "path": PRIVATE_FILE,
        }
        self.episode = {
            "id": 110, "seriesId": 71, "seasonNumber": 0, "episodeNumber": 3,
            "title": "Synthetic Special", "monitored": True, "hasFile": False,
            "airDateUtc": DATE, "overview": PRIVATE_LOG,
        }
        self.movie = {
            "id": 141, "tmdbId": 520, "title": "Synthetic Movie", "year": 2024,
            "monitored": True, "hasFile": False, "isAvailable": True,
            "minimumAvailability": "released", "status": "released",
            "movieFile": {"path": PRIVATE_FILE},
        }
        sonarr_item = {"seriesId": 71, "episodeId": 110, "series": self.series, "episode": self.episode}
        radarr_item = {"movieId": 141, "movie": self.movie}
        queue = {
            "id": 906, "title": PRIVATE_RELEASE, "status": "completed", "quality": QUALITY,
            "trackedDownloadStatus": "warning", "trackedDownloadState": "importPending",
            "size": 2000000, "sizeleft": 0, "outputPath": PRIVATE_FILE,
            "errorMessage": PRIVATE_LOG, "statusMessages": [
                {"title": PRIVATE_RELEASE, "messages": [PRIVATE_MESSAGE]},
            ],
        }
        history = {
            "id": 94, "sourceTitle": PRIVATE_RELEASE, "eventType": "downloadFolderImported",
            "quality": QUALITY, "qualityCutoffNotMet": False, "date": DATE,
            "data": {"droppedPath": PRIVATE_FILE, "message": PRIVATE_LOG, "ip": PRIVATE_IP},
        }
        missing_episodes = [
            {**self.episode, "id": 110 + index, "episodeNumber": 3 + index, "series": self.series}
            for index in range(11)
        ]
        missing_episodes[1]["title"] = f"Synthetic {RADARR_TOKEN}"
        failed_queue = {**queue, "id": 907, "status": "failed", "trackedDownloadState": "failed"}
        self.sonarr_routes = {
            SONARR_MISSING: page(*missing_episodes),
            SONARR_QUEUE: page({**queue, **sonarr_item}, {**failed_queue, **sonarr_item}),
            SONARR_HISTORY: page({**history, **sonarr_item}, number=2, total=11),
            SONARR_SERIES: [self.series],
            SONARR_SEASON: [{**self.episode, "seasonNumber": 1}, self.episode],
        }
        self.radarr_routes = {
            RADARR_MISSING: page(self.movie),
            RADARR_QUEUE: page({**queue, **radarr_item}),
            RADARR_HISTORY: page({**history, **radarr_item}),
            RADARR_MOVIE: [self.movie],
        }
        self.sonarr_url, self.sonarr_calls, self.sonarr_denied = self.upstream(
            self.sonarr_routes, header="X-Api-Key", credential=SONARR_TOKEN,
        )
        self.radarr_url, self.radarr_calls, _ = self.upstream(
            self.radarr_routes, header="X-Api-Key", credential=RADARR_TOKEN,
        )
        self.sonarr_environment = {"SONARR_URL": self.sonarr_url, "SONARR_TOKEN": SONARR_TOKEN}
        self.radarr_environment = {"RADARR_URL": self.radarr_url, "RADARR_TOKEN": RADARR_TOKEN}

    def assert_private_data_absent(self, response):
        wire = json.dumps(response)
        for marker in (
            PRIVATE, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG, PRIVATE_RELEASE, PRIVATE_MESSAGE,
            SONARR_TOKEN, RADARR_TOKEN, self.sonarr_url, self.radarr_url,
        ):
            self.assertNotIn(marker, wire)

    def report(self, tool, arguments=None):
        result = self.call(tool, arguments)
        self.assert_private_data_absent(result)
        self.assertFalse(result.get("isError"), result)
        return result["structuredContent"]

    def assert_expected_fields(self, actual, **expected):
        self.assertEqual({key: actual[key] for key in expected}, expected)

    def assert_episode(self, item):
        self.assert_expected_fields(
            item, episode_id=110, series_id=71, tvdb_id=420,
            series_title="Synthetic Series", episode_title="Synthetic Special",
            season_number=0, episode_number=3, monitored=True, has_file=False,
        )

    def assert_movie(self, item):
        self.assert_expected_fields(
            item, movie_id=141, tmdb_id=520, title="Synthetic Movie",
            year=2024, monitored=True, has_file=False, is_available=True,
        )

    def assert_only_calls(self, calls, credential, *paths):
        self.assertEqual(calls, [("GET", path, credential, None, None) for path in paths])

    def test_arr_diagnostics_use_fixed_read_routes_and_return_safe_evidence(self):
        self.start({**self.sonarr_environment, **self.radarr_environment})
        for service, assert_media in (("sonarr", self.assert_episode), ("radarr", self.assert_movie)):
            with self.subTest(service=service):
                missing = self.report(f"{service}_missing")
                self.assert_expected_fields(
                    missing, page=1, total=11 if service == "sonarr" else 1,
                    has_more=(service == "sonarr"),
                )
                self.assertEqual(len(missing["items"]), 10 if service == "sonarr" else 1)
                assert_media(missing["items"][0])
                if service == "sonarr":
                    self.assertIsNone(missing["items"][1]["episode_title"])

                queued = self.report(f"{service}_queue")["items"]
                assert_media(queued[0])
                self.assert_expected_fields(
                    queued[0], queue_id=906, status="completed", tracked_download_status="warning",
                    tracked_download_state="importPending", reason="import_warning",
                )
                if service == "sonarr":
                    self.assert_expected_fields(queued[1], queue_id=907, reason="download_failed")

                arguments = {"page": 2} if service == "sonarr" else {}
                history = self.report(f"{service}_history", arguments)
                self.assert_expected_fields(history, page=arguments.get("page", 1), has_more=False)
                event, = history["items"]
                assert_media(event)
                self.assert_expected_fields(
                    event, event_type="downloadFolderImported", date=DATE,
                    quality={"id": 7, "name": "Bluray-1080p"}, quality_cutoff_not_met=False,
                )

        episode = self.report("sonarr_episode", EPISODE_ARGUMENTS)
        self.assertIs(episode["found"], True)
        self.assert_episode(episode)
        movie = self.report("radarr_movie", MOVIE_ARGUMENTS)
        self.assertIs(movie["found"], True)
        self.assert_movie(movie)
        self.assert_only_calls(
            self.sonarr_calls, SONARR_TOKEN,
            SONARR_MISSING, SONARR_QUEUE, SONARR_HISTORY, SONARR_SERIES, SONARR_SEASON,
        )
        self.assert_only_calls(
            self.radarr_calls, RADARR_TOKEN, RADARR_MISSING, RADARR_QUEUE, RADARR_HISTORY, RADARR_MOVIE,
        )

    def test_tool_discovery_requires_each_integration(self):
        for environment, enabled, disabled in (
            (self.sonarr_environment, SONARR_TOOLS, RADARR_TOOLS),
            (self.radarr_environment, RADARR_TOOLS, SONARR_TOOLS),
        ):
            with self.subTest(enabled=enabled):
                self.start(environment)
                definitions = self.request("tools/list", {})["tools"]
                self.assertEqual({tool["name"] for tool in definitions}, TOOLS | enabled)
                for tool in definitions:
                    self.assertTrue(tool["annotations"]["readOnlyHint"])
                    self.assertFalse(tool["annotations"]["destructiveHint"])
                for tool in sorted(disabled):
                    arguments = {
                        "sonarr_episode": EPISODE_ARGUMENTS, "radarr_movie": MOVIE_ARGUMENTS,
                    }.get(tool, {})
                    response = self.exchange("tools/call", {"name": tool, "arguments": arguments})
                    self.assertIn("error", response)
                    self.assert_private_data_absent(response)
        self.assertFalse(self.sonarr_calls)
        self.assertFalse(self.radarr_calls)

    def test_invalid_arguments_are_redacted_and_skip_upstream_requests(self):
        self.start({**self.sonarr_environment, **self.radarr_environment})
        for tool, arguments in (
            ("sonarr_missing", {"page": 0}),
            ("radarr_queue", {"page": 65536}),
            ("sonarr_history", {"page": PRIVATE_FILE}),
            ("radarr_history", {"pageSize": 100}),
            ("sonarr_episode", {**EPISODE_ARGUMENTS, "tvdb_id": 0}),
            ("sonarr_episode", {**EPISODE_ARGUMENTS, "season": -1}),
            ("sonarr_episode", {**EPISODE_ARGUMENTS, "episode": 0}),
            ("sonarr_episode", {"tvdb_id": 420, "season": 0}),
            ("sonarr_episode", {**EPISODE_ARGUMENTS, "tvdb_id": 2147483648}),
            ("radarr_movie", {"tmdb_id": 2147483648}),
            ("radarr_movie", {"tmdb_id": 4294967296}),
            ("radarr_movie", {"tmdb_id": PRIVATE_FILE}),
        ):
            with self.subTest(tool=tool, arguments=arguments):
                result = self.exchange("tools/call", {"name": tool, "arguments": arguments})
                self.assertTrue("error" in result or result.get("result", {}).get("isError"))
                self.assert_private_data_absent(result)
        self.assertFalse(self.sonarr_calls)
        self.assertFalse(self.radarr_calls)

    def test_lookups_reject_mismatched_identifiers(self):
        self.sonarr_routes[SONARR_SERIES] = [{**self.series, "tvdbId": 421}]
        self.radarr_routes[RADARR_MOVIE] = [{**self.movie, "tmdbId": 521}]
        self.start({**self.sonarr_environment, **self.radarr_environment})
        self.assert_expected_fields(
            self.report("sonarr_episode", EPISODE_ARGUMENTS), found=False, reason="series_not_found",
        )
        self.assert_expected_fields(
            self.report("radarr_movie", MOVIE_ARGUMENTS), found=False, reason="movie_not_found",
        )
        self.assert_only_calls(self.sonarr_calls, SONARR_TOKEN, SONARR_SERIES)
        self.sonarr_routes[SONARR_SERIES] = [self.series]
        self.sonarr_routes[SONARR_SEASON] = [
            {**self.episode, "seriesId": 72}, {**self.episode, "seasonNumber": 1},
            {**self.episode, "episodeNumber": 4},
        ]
        self.assert_expected_fields(
            self.report("sonarr_episode", EPISODE_ARGUMENTS), found=False, reason="episode_not_found",
        )
        self.assert_only_calls(self.sonarr_calls, SONARR_TOKEN, SONARR_SERIES, SONARR_SERIES, SONARR_SEASON)
        self.assert_only_calls(self.radarr_calls, RADARR_TOKEN, RADARR_MOVIE)

    def test_upstream_http_and_shape_errors_are_redacted(self):
        self.sonarr_denied.add(SONARR_QUEUE)
        self.radarr_routes[RADARR_MISSING] = {**page(), "records": {"message": PRIVATE_LOG}}
        self.start({**self.sonarr_environment, **self.radarr_environment})
        for tool in ("sonarr_queue", "radarr_missing"):
            with self.subTest(tool=tool):
                result = self.call(tool)
                self.assertTrue(result["isError"])
                self.assert_private_data_absent(result)
