"""Exercise the Lingarr queue tool through stdio with synthetic metadata."""

import json

from test_integrations import MediaMcpProcess, PRIVATE, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG

KEY = "fixture-lingarr-key"
TOOL = "lingarr_queue"
QUEUE = "/api/TranslationRequest/requests?orderBy=CreatedAt&ascending=true&pageSize=10&pageNumber={page}"
DATE = "2026-01-02T03:04:05+00:00"
TITLE = "Synthetic private subtitle title"


class MediaLingarr(MediaMcpProcess):
    def setUp(self):
        super().setUp()
        base = {
            "id": 71, "mediaId": 18, "mediaType": "Episode", "jobType": "Translation",
            "title": TITLE, "subtitleToTranslate": PRIVATE_FILE,
            "translatedSubtitle": PRIVATE_FILE, "errorMessage": PRIVATE_LOG,
            "stackTrace": f"{PRIVATE_LOG} {PRIVATE_IP} {KEY}", "jobId": PRIVATE,
            "createdAt": DATE, "updatedAt": DATE,
        }
        statuses = ["Pending", "InProgress", "Completed", "Failed", "Cancelled", "Interrupted"]
        self.first = QUEUE.format(page=1)
        self.second = QUEUE.format(page=2)
        self.routes = {
            self.first: {
                "pageNumber": 1, "pageSize": 10, "totalCount": 11,
                "items": [
                    {**base, "id": 71 - i, "status": statuses[i % len(statuses)]}
                    for i in range(10)
                ],
            },
            self.second: {
                "pageNumber": 2, "pageSize": 10, "totalCount": 11,
                "items": [{**base, "id": 61, "status": "Completed", "mediaType": "Movie",
                           "jobType": "Proofread", "completedAt": DATE}],
            },
        }
        self.url, self.calls, self.denied = self.upstream(
            self.routes, header="X-Api-Key", credential=KEY,
        )
        self.environment = {"LINGARR_URL": self.url, "LINGARR_TOKEN": KEY}

    def assert_private_data_absent(self, response):
        wire = json.dumps(response)
        for marker in (PRIVATE, PRIVATE_FILE, PRIVATE_IP, PRIVATE_LOG, TITLE, KEY, self.url):
            self.assertNotIn(marker, wire)

    def test_paginated_queue_uses_fixed_authenticated_reads(self):
        self.start(self.environment)
        tools = self.request("tools/list", {})["tools"]
        definition = next(tool for tool in tools if tool["name"] == TOOL)
        self.assertTrue(definition["annotations"]["readOnlyHint"])
        self.assertFalse(definition["annotations"]["destructiveHint"])

        first = self.call(TOOL)
        self.assert_private_data_absent(first)
        result = first["structuredContent"]
        items = result.pop("items")
        self.assertEqual(result, {"page": 1, "page_size": 10, "total": 11, "has_more": True})
        self.assertEqual(len(items), 10)
        self.assertEqual([item["status"] for item in items[:6]], [
            "pending", "in_progress", "completed", "failed", "cancelled", "interrupted",
        ])
        self.assertEqual(items[0], {
            "request_id": 71, "media_id": 18, "media_type": "episode", "job_type": "translation",
            "status": "pending", "created_at": DATE, "updated_at": DATE, "completed_at": None,
        })

        second = self.call(TOOL, {"page": 2})
        self.assert_private_data_absent(second)
        result = second["structuredContent"]
        self.assertEqual(result, {
            "page": 2, "page_size": 10, "total": 11, "has_more": False,
            "items": [{**items[0], "request_id": 61, "media_type": "movie", "job_type": "proofread",
                       "status": "completed", "completed_at": DATE}],
        })
        self.assertEqual(self.calls, [("GET", path, KEY, None, None) for path in (self.first, self.second)])

    def test_missing_credential_and_bad_arguments_do_not_contact_lingarr(self):
        self.start({"LINGARR_URL": self.url})
        tools = self.request("tools/list", {})["tools"]
        self.assertNotIn(TOOL, {tool["name"] for tool in tools})
        response = self.exchange("tools/call", {"name": TOOL, "arguments": {}})
        self.assertIn("error", response)
        self.assert_private_data_absent(response)

        self.start(self.environment)
        for arguments in ({"page": 0}, {"page": 65536}, {"page": PRIVATE_FILE}, {"path": PRIVATE_FILE}):
            with self.subTest(arguments=arguments):
                response = self.exchange("tools/call", {"name": TOOL, "arguments": arguments})
                self.assertTrue("error" in response or response.get("result", {}).get("isError"))
                self.assert_private_data_absent(response)
        self.assertEqual(self.calls, [])

    def test_errors_are_redacted_and_unexpected_pagination_is_rejected(self):
        self.denied.add(self.first)
        self.routes[self.second]["pageNumber"] = 1
        self.start(self.environment)
        for page in (1, 2):
            with self.subTest(page=page):
                response = self.call(TOOL, {"page": page})
                self.assertTrue(response["isError"])
                self.assert_private_data_absent(response)
        self.assertEqual(self.calls, [("GET", path, KEY, None, None) for path in (self.first, self.second)])
