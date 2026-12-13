"""Verify Seerr request diagnostics over stdio with synthetic metadata."""

import json

from test_integrations import (
    GRAFANA_TOOLS, MediaMcpProcess, PRIVATE, PRIVATE_EMAIL, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG, TOOLS,
)

SEERR_KEY = "fixture-seerr-key"
SEERR_TOOLS = {"seerr_status", "seerr_requests"}
STATUS = "/api/v1/request/count"
REQUESTS = "/api/v1/request?take=10&skip={skip}&filter={filter}&sort=added"
FIRST_PAGE = REQUESTS.format(skip=0, filter="all")
PENDING_PAGE = REQUESTS.format(skip=10, filter="pending")
PRIVATE_USER = "Synthetic private request account"
PRIVATE_USER_ID = 999019
PRIVATE_TITLE = "Synthetic private request title"
DATE = "2026-01-02T03:04:05Z"
COUNTS = {
    "total": 12, "movie": 1, "tv": 11, "pending": 11, "approved": 1,
    "declined": 0, "processing": 1, "available": 1, "completed": 0,
}


def request_page(*rows, page, total, pages):
    return {
        "pageInfo": {"page": page, "pageSize": 10, "results": total, "pages": pages},
        "results": list(rows),
    }


class MediaRequests(MediaMcpProcess):
    def setUp(self):
        super().setUp()
        common = {
            "createdAt": DATE, "updatedAt": DATE, "rootFolder": PRIVATE_FILE,
            "requestedBy": {
                "id": PRIVATE_USER_ID, "displayName": PRIVATE_USER, "email": PRIVATE_EMAIL,
            },
            "modifiedBy": {"displayName": PRIVATE_USER, "email": PRIVATE_EMAIL},
            "errorMessage": PRIVATE_LOG, "details": PRIVATE_IP,
        }
        self.movie = {
            **common, "id": 41, "status": 2, "type": "movie", "is4k": False,
            "media": {"mediaType": "movie", "tmdbId": 501, "status": 5, "status4k": 2, "title": PRIVATE_TITLE},
        }
        self.tv = {
            **common, "id": 82, "status": 1, "type": "tv", "is4k": True,
            "media": {
                "mediaType": "tv", "tmdbId": 502, "tvdbId": 602, "status": 5, "status4k": 3,
                "title": PRIVATE_TITLE, "externalServiceUrl": f"https://{PRIVATE_IP}/",
            },
            "seasons": [{"seasonNumber": 2, "status": 1, "message": PRIVATE_LOG}],
        }
        self.seerr_routes = {
            STATUS: {**COUNTS, "raw": f"{PRIVATE_LOG} {SEERR_KEY}"},
            FIRST_PAGE: request_page(
                self.movie, *({**self.tv, "id": 61 + i} for i in range(10)),
                page=1, total=12, pages=2,
            ),
            PENDING_PAGE: request_page(self.tv, page=2, total=11, pages=2),
        }
        self.seerr_url, self.seerr_calls, self.seerr_denied = self.upstream(
            self.seerr_routes, header="X-Api-Key", credential=SEERR_KEY,
        )
        self.seerr_environment = {"SEERR_URL": self.seerr_url, "SEERR_TOKEN": SEERR_KEY}

    def assert_private_data_absent(self, response):
        wire = json.dumps(response)
        for marker in (
            PRIVATE, PRIVATE_EMAIL, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG,
            PRIVATE_USER, str(PRIVATE_USER_ID), PRIVATE_TITLE, SEERR_KEY, self.seerr_url,
        ):
            self.assertNotIn(marker, wire)

    def report(self, tool, arguments=None):
        result = self.call(tool, arguments)
        self.assert_private_data_absent(result)
        self.assertFalse(result.get("isError"), result)
        return result["structuredContent"]

    def assert_expected_fields(self, actual, **expected):
        self.assertEqual({key: actual[key] for key in expected}, expected)

    def assert_only_calls(self, *paths):
        self.assertEqual(self.seerr_calls, [("GET", path, SEERR_KEY, None, None) for path in paths])

    def test_request_counts_and_pages_use_fixed_authenticated_reads(self):
        self.start(self.seerr_environment)
        definitions = self.request("tools/list", {})["tools"]
        self.assertEqual({tool["name"] for tool in definitions}, TOOLS | SEERR_TOOLS)
        for tool in definitions:
            self.assertTrue(tool["annotations"]["readOnlyHint"])
            self.assertFalse(tool["annotations"]["destructiveHint"])

        self.assertEqual(self.report("seerr_status"), COUNTS)
        first = self.report("seerr_requests")
        self.assert_expected_fields(first, page=1, total=12, has_more=True, pending_only=False)
        self.assertEqual(len(first["items"]), 10)
        self.assert_expected_fields(
            first["items"][0], request_id=41, request_status="approved", media_type="movie",
            tmdb_id=501, is_4k=False, availability="available", availability_standard="available",
            availability_4k="pending",
        )

        pending = self.report("seerr_requests", {"page": 2, "pending_only": True})
        self.assert_expected_fields(pending, page=2, total=11, has_more=False, pending_only=True)
        request, = pending["items"]
        self.assert_expected_fields(
            request, request_id=82, request_status="pending", media_type="tv", tmdb_id=502, tvdb_id=602,
            is_4k=True, availability="processing", availability_standard="available",
            availability_4k="processing", created_at=DATE, updated_at=DATE,
            seasons_total=1, seasons_truncated=False,
            seasons=[{"season_number": 2, "request_status": "pending"}],
        )
        self.assert_only_calls(STATUS, FIRST_PAGE, PENDING_PAGE)

    def test_bad_arguments_and_disabled_tools_do_not_contact_seerr(self):
        self.start(self.seerr_environment)
        for arguments in (
            {"page": 0}, {"page": 65536}, {"page": PRIVATE_FILE},
            {"pending_only": "true"}, {"pending_only": 1}, {"path": PRIVATE_FILE},
        ):
            with self.subTest(arguments=arguments):
                result = self.exchange("tools/call", {"name": "seerr_requests", "arguments": arguments})
                self.assertTrue("error" in result or result.get("result", {}).get("isError"))
                self.assert_private_data_absent(result)
        self.assert_only_calls()

        grafana, grafana_calls, _ = self.upstream({})
        self.start({"GRAFANA_URL": grafana, "GRAFANA_TOKEN": "fixture-grafana-key"})
        definitions = self.request("tools/list", {})["tools"]
        self.assertEqual({tool["name"] for tool in definitions}, TOOLS | GRAFANA_TOOLS)
        for tool in sorted(SEERR_TOOLS):
            result = self.exchange("tools/call", {"name": tool, "arguments": {}})
            self.assertIn("error", result)
            self.assert_private_data_absent(result)
        self.assert_only_calls()
        self.assertFalse(grafana_calls)

    def test_upstream_errors_and_failed_filter_are_redacted(self):
        self.seerr_denied.add(STATUS)
        self.seerr_routes[PENDING_PAGE] = request_page(self.movie, page=2, total=11, pages=2)
        self.start(self.seerr_environment)
        for tool, arguments in (
            ("seerr_status", {}),
            ("seerr_requests", {"page": 2, "pending_only": True}),
        ):
            with self.subTest(tool=tool):
                result = self.call(tool, arguments)
                self.assertTrue(result["isError"])
                self.assert_private_data_absent(result)
        self.assert_only_calls(STATUS, PENDING_PAGE)
