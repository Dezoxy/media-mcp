"""Verify Bazarr diagnostics over stdio with synthetic metadata."""

import json

from test_integrations import GRAFANA_TOOLS, MediaMcpProcess, PRIVATE, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG, TOOLS

BAZARR_KEY = "fixture-bazarr-key"
BAZARR_TOOLS = {
    "bazarr_missing_movies", "bazarr_missing_episodes", "bazarr_health", "bazarr_movie", "bazarr_episode",
}
MOVIE = "/api/movies?radarrid%5B%5D=500&length=10"
EPISODE = "/api/episodes?episodeid%5B%5D=623"
MOVIES_FIRST_PAGE = "/api/movies/wanted?start=0&length=10"
EPISODES_SECOND_PAGE = "/api/episodes/wanted?start=10&length=10"
HEALTH = "/api/system/health"
HUNGARIAN = {"code2": "hu", "code3": "hun", "forced": True, "hi": False}
ENGLISH = {"code2": "en", "code3": "eng", "forced": False, "hi": True}


class MediaSubtitles(MediaMcpProcess):
    def setUp(self):
        super().setUp()
        movies = [
            {
                "radarrId": 500 + index, "title": f"Synthetic Movie {index}",
                "missing_subtitles": [{**ENGLISH, "path": PRIVATE_FILE, "name": PRIVATE_LOG}],
                "path": PRIVATE_FILE, "provider_response": PRIVATE_IP,
            }
            for index in range(11)
        ]
        movies[0]["missing_subtitles"].append(HUNGARIAN)
        movies[-1]["missing_subtitles"].append(HUNGARIAN)
        self.bazarr_routes = {
            MOVIES_FIRST_PAGE: {"data": movies, "total": 12},
            EPISODES_SECOND_PAGE: {"data": [{
                "seriesTitle": "Synthetic Series", "sonarrSeriesId": 620, "sonarrEpisodeId": 623,
                "episode_number": "1x3", "missing_subtitles": [ENGLISH],
                "path": PRIVATE_FILE, "error": PRIVATE_LOG, "provider": BAZARR_KEY,
            }], "total": 11},
            HEALTH: {"data": [
                {"object": "Synthetic provider", "issue": f"{PRIVATE_FILE} {BAZARR_KEY}"},
                {"object": PRIVATE_IP, "issue": PRIVATE_LOG},
            ]},
        }
        self.bazarr_url, self.bazarr_calls, self.bazarr_denied = self.upstream(
            self.bazarr_routes, header="X-Api-Key", credential=BAZARR_KEY,
        )
        self.bazarr_environment = {"BAZARR_URL": self.bazarr_url, "BAZARR_TOKEN": BAZARR_KEY}

    def assert_private_data_absent(self, response):
        wire = json.dumps(response)
        for marker in (PRIVATE, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG, BAZARR_KEY, self.bazarr_url):
            self.assertNotIn(marker, wire)

    def report(self, tool, arguments=None):
        result = self.call(tool, arguments)
        self.assert_private_data_absent(result)
        self.assertFalse(result.get("isError"), result)
        return result["structuredContent"]

    def assert_expected_fields(self, actual, **expected):
        self.assertEqual({key: actual[key] for key in expected}, expected)

    def assert_only_calls(self, *paths):
        self.assertEqual(self.bazarr_calls, [("GET", path, BAZARR_KEY, None, None) for path in paths])

    def test_wanted_movies_filter_language_only_within_the_bounded_page(self):
        self.start(self.bazarr_environment)
        tools = self.request("tools/list", {})["tools"]
        self.assertEqual({tool["name"] for tool in tools}, TOOLS | BAZARR_TOOLS)
        for tool in tools:
            self.assertTrue(tool["annotations"]["readOnlyHint"])
            self.assertFalse(tool["annotations"]["destructiveHint"])

        wanted = self.report("bazarr_missing_movies")
        self.assert_expected_fields(
            wanted, page=1, total=12, has_more=True, language=None, filter_scope="page",
            scanned=10, matched=10,
        )
        self.assertEqual(len(wanted["items"]), 10)
        first = wanted["items"][0]
        self.assert_expected_fields(
            first, title="Synthetic Movie 0", radarr_id=500,
            missing_subtitles_total=2, missing_subtitles_truncated=False,
        )
        self.assertCountEqual(first["missing_subtitles"], [ENGLISH, HUNGARIAN])

        filtered = self.report("bazarr_missing_movies", {"language": "hu"})
        self.assert_expected_fields(
            filtered, page=1, total=12, has_more=True, language="hu", filter_scope="page",
            scanned=10, matched=1,
        )
        movie, = filtered["items"]
        self.assert_expected_fields(movie, radarr_id=500, missing_subtitles=[HUNGARIAN])
        self.assert_only_calls(MOVIES_FIRST_PAGE, MOVIES_FIRST_PAGE)

    def test_episode_pagination_keeps_safe_identifiers_and_flags(self):
        self.start(self.bazarr_environment)
        result = self.report("bazarr_missing_episodes", {"page": 2, "language": "en"})
        self.assert_expected_fields(
            result, page=2, total=11, has_more=False, language="en", filter_scope="page",
            scanned=1, matched=1,
        )
        episode, = result["items"]
        self.assert_expected_fields(
            episode, series_title="Synthetic Series", sonarr_series_id=620, sonarr_episode_id=623,
            season_number=1, episode_number=3, missing_subtitles=[ENGLISH],
        )
        empty = self.report("bazarr_missing_episodes", {"page": 2, "language": "hu"})
        self.assert_expected_fields(
            empty, total=11, has_more=False, scanned=1, matched=0, items=[],
        )
        self.assert_only_calls(EPISODES_SECOND_PAGE, EPISODES_SECOND_PAGE)

    def test_exact_lookup_projects_only_language_variants_and_local_ids(self):
        row = {
            "title": "Synthetic", "monitored": True, "path": PRIVATE_FILE,
            "subtitles": [{**ENGLISH, "path": PRIVATE_FILE}, {"code2": PRIVATE_LOG}],
            "missing_subtitles": [{**HUNGARIAN, "token": BAZARR_KEY}] * 21,
        }
        self.bazarr_routes[MOVIE] = {"data": [{**row, "radarrId": 500}], "total": 1}
        self.bazarr_routes[EPISODE] = {"data": [{
            **row, "sonarrEpisodeId": 623, "sonarrSeriesId": 620, "season": 0, "episode": 3,
        }]}
        self.start(self.bazarr_environment)
        movie = self.report("bazarr_movie", {"radarr_id": 500})
        self.assert_expected_fields(movie, found=True, monitored=True, radarr_id=500)
        self.assertEqual(movie["available"], {"variants": [ENGLISH], "total": 2, "incomplete": True})
        self.assertEqual(movie["missing"], {"variants": [HUNGARIAN] * 20, "total": 21, "incomplete": True})
        episode = self.report("bazarr_episode", {"sonarr_episode_id": 623})
        self.assert_expected_fields(
            episode, found=True, sonarr_series_id=620, sonarr_episode_id=623, season_number=0,
            episode_number=3, available=movie["available"], missing=movie["missing"],
        )
        self.assert_only_calls(MOVIE, EPISODE)

    def test_unmatched_duplicate_and_wrong_ids_never_select_a_different_item(self):
        args = {"radarr_id": 500}
        self.bazarr_routes[MOVIE] = {"data": [], "total": 0}
        self.start(self.bazarr_environment)
        self.assertEqual(self.report("bazarr_movie", args), {"found": False})
        row = {"radarrId": 500, "subtitles": [], "missing_subtitles": []}
        for data in ({"data": [{**row, "radarrId": 501}]}, {"data": [row, row]},
                     {"data": [row], "total": 2}, {"data": [], "total": 1}):
            self.bazarr_routes[MOVIE] = data
            result = self.call("bazarr_movie", args)
            self.assertTrue(result["isError"])
            self.assert_private_data_absent(result)
        self.assert_only_calls(*([MOVIE] * 5))

    def test_health_returns_only_count_and_redacts_upstream_errors(self):
        self.start(self.bazarr_environment)
        self.assertEqual(self.report("bazarr_health"), {"issue_count": 2})

        self.bazarr_routes[HEALTH] = {"data": {"message": PRIVATE_LOG}}
        malformed = self.call("bazarr_health")
        self.assertTrue(malformed["isError"])
        self.assert_private_data_absent(malformed)

        self.bazarr_denied.add(HEALTH)
        denied = self.call("bazarr_health")
        self.assertTrue(denied["isError"])
        self.assert_private_data_absent(denied)
        self.assert_only_calls(HEALTH, HEALTH, HEALTH)

    def test_invalid_args_and_disabled_tools_do_not_contact_bazarr(self):
        self.start(self.bazarr_environment)
        for tool, arguments in (
            ("bazarr_movie", {"radarr_id": 0}),
            ("bazarr_episode", {"sonarr_episode_id": -1}),
            ("bazarr_episode", {"sonarr_episode_id": 1, "path": PRIVATE_FILE}),
            ("bazarr_missing_movies", {"language": "HU"}),
            ("bazarr_missing_movies", {"language": "hú"}),
            ("bazarr_missing_movies", {"language": "eng"}),
            ("bazarr_missing_episodes", {"language": "h1"}),
            ("bazarr_missing_episodes", {"language": PRIVATE_FILE}),
            ("bazarr_missing_episodes", {"page": 0}),
            ("bazarr_missing_episodes", {"page": 65536}),
            ("bazarr_missing_movies", {"path": PRIVATE_FILE}),
        ):
            with self.subTest(tool=tool, arguments=arguments):
                result = self.exchange("tools/call", {"name": tool, "arguments": arguments})
                self.assertTrue("error" in result or result.get("result", {}).get("isError"))
                self.assert_private_data_absent(result)
        self.assert_only_calls()

        health_url, calls, _ = self.upstream({})
        self.start({"GRAFANA_URL": health_url, "GRAFANA_TOKEN": "fixture-grafana-key"})
        tools = self.request("tools/list", {})["tools"]
        self.assertEqual({tool["name"] for tool in tools}, TOOLS | GRAFANA_TOOLS)
        for tool in sorted(BAZARR_TOOLS):
            response = self.exchange("tools/call", {"name": tool, "arguments": {}})
            self.assertIn("error", response)
            self.assert_private_data_absent(response)
        self.assert_only_calls()
        self.assertFalse(calls)
