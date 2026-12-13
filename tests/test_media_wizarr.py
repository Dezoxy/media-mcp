"""Verify Wizarr's count-only diagnostic over stdio with a synthetic upstream."""

import json

from test_integrations import MediaMcpProcess, PRIVATE, PRIVATE_EMAIL

TOOL = "wizarr_status"
STATUS = "/api/status"
KEY = "fixture-wizarr-key"
INVITE = "fixture-private-invite-code"
COUNTS = {"users": 5, "invites": 7, "pending": 2, "expired": 1}


class MediaWizarr(MediaMcpProcess):
    def setUp(self):
        super().setUp()
        self.routes = {
            STATUS: {**COUNTS, "email": PRIVATE_EMAIL, "invite_code": INVITE, "key": KEY},
        }
        self.url, self.calls, self.denied = self.upstream(
            self.routes, header="X-API-Key", credential=KEY,
        )
        self.environment = {"WIZARR_URL": self.url, "WIZARR_TOKEN": KEY}

    def assert_private_data_absent(self, result):
        wire = json.dumps(result)
        for marker in (PRIVATE, PRIVATE_EMAIL, INVITE, KEY, self.url):
            self.assertNotIn(marker, wire)

    def test_reads_only_the_authenticated_aggregate_endpoint(self):
        self.start(self.environment)
        definitions = {tool["name"]: tool for tool in self.request("tools/list", {})["tools"]}
        tool = definitions[TOOL]
        self.assertTrue(tool["annotations"]["readOnlyHint"])
        self.assertFalse(tool["annotations"]["destructiveHint"])

        result = self.call(TOOL)
        self.assertFalse(result.get("isError"), result)
        self.assertEqual(result["structuredContent"], COUNTS)
        self.assert_private_data_absent(result)
        self.assertEqual(self.calls, [("GET", STATUS, KEY, None, None)])

    def test_bad_upstream_response_and_rejected_key_are_redacted(self):
        self.start(self.environment)
        for fields in ({"users": -1}, {"pending": "2"}, {"expired": None}):
            with self.subTest(fields=fields):
                self.routes[STATUS] = {**COUNTS, **fields, "email": PRIVATE_EMAIL}
                result = self.call(TOOL)
                self.assertTrue(result["isError"])
                self.assert_private_data_absent(result)

        self.denied.add(STATUS)
        result = self.call(TOOL)
        self.assertTrue(result["isError"])
        self.assert_private_data_absent(result)
        self.assertEqual(self.calls, [("GET", STATUS, KEY, None, None)] * 4)

    def test_rejects_unknown_arguments_without_contacting_wizarr(self):
        self.start(self.environment)
        result = self.exchange("tools/call", {"name": TOOL, "arguments": {"path": INVITE}})
        self.assertTrue("error" in result or result.get("result", {}).get("isError"))
        self.assert_private_data_absent(result)
        self.assertEqual(self.calls, [])

    def test_url_only_configuration_does_not_expose_authenticated_tool(self):
        self.start({"WIZARR_URL": self.url})
        definitions = {tool["name"] for tool in self.request("tools/list", {})["tools"]}
        self.assertNotIn(TOOL, definitions)
        result = self.exchange("tools/call", {"name": TOOL, "arguments": {}})
        self.assertIn("error", result)
        self.assert_private_data_absent(result)
        self.assertEqual(self.calls, [])
