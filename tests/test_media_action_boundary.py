"""Exercise the owner-only HTTP boundary with synthetic, raw loopback requests."""

import errno
import http.client
import json
import socket
import subprocess

from action_support import ACTION_TOKEN, PROTOCOL
from actions_engine import ActionServer

PROVIDER_KEY = "synthetic-sonarr-write-key_24"
DIAGNOSTIC_TOKEN = "test-diagnostics-" + "0" * 24
PRIVATE = "synthetic-private-http-input_24"
ADVISORY = "plex_stop_session"
OPERATION = "sonarr_set_episode_monitored"
LIST = {"id": 19, "method": "tools/list", "params": {}}
LIST_BODY = json.dumps({"jsonrpc": "2.0", **LIST}).encode()
MAX_BODY = 64 * 1024


class MediaActionBoundary(ActionServer):
    def raw_post(self, body=LIST_BODY, *, path="/mcp", headers=(), host=None,
                 authorization=(f"Bearer {ACTION_TOKEN}",), chunked=False):
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            connection.putrequest("POST", path, skip_host=True)
            connection.putheader("Host", self.bind if host is None else host)
            connection.putheader("Content-Type", "application/json")
            connection.putheader("Accept", "application/json, text/event-stream")
            connection.putheader("MCP-Protocol-Version", PROTOCOL)
            for value in authorization:
                connection.putheader("Authorization", value)
            for name, value in headers:
                connection.putheader(name, value)
            if chunked:
                connection.putheader("Transfer-Encoding", "chunked")
                connection.endheaders((body[:32768], body[32768:]), encode_chunked=True)
            else:
                connection.putheader("Content-Length", str(len(body)))
                connection.endheaders(body)
            reply = connection.getresponse()
            return reply.status, reply.read(), {
                name.lower(): value for name, value in reply.getheaders()
            }
        finally:
            connection.close()

    def assert_redacted(self, wire):
        for marker in (ACTION_TOKEN, PROVIDER_KEY, DIAGNOSTIC_TOKEN, PRIVATE, str(self.home)):
            self.assertNotIn(marker.encode(), wire)

    def test_listener_port_stays_reserved_during_provider_setup(self):
        with socket.socket() as competing:
            with self.assertRaises(OSError) as exc:
                competing.bind(("127.0.0.1", self.port))
            self.assertEqual(exc.exception.errno, errno.EADDRINUSE)
        upstream = self.mock_provider()
        self.start()
        self.assertEqual(self.call("action_catalogue")["structuredContent"]["operations"], [])
        self.assertEqual(upstream.requests, [])

    def test_owner_listener_requires_expected_host_and_no_origin(self):
        self.start()
        for host in (self.bind, f"localhost:{self.port}"):
            with self.subTest(host=host):
                status, body, headers = self.raw_post(host=host)
                self.assertEqual(status, 200, body)
                self.assertEqual(headers.get("cache-control"), "no-store")
                self.assertNotIn("location", headers)
        for host in ("synthetic-untrusted.invalid", "127.0.0.1:0"):
            with self.subTest(host=host):
                status, body, headers = self.raw_post(host=host)
                self.assertIn(status, (400, 403, 421), body)
                self.assertNotIn("location", headers)
        for origin in ("null", f"http://{self.bind}", "https://synthetic-untrusted.invalid"):
            with self.subTest(origin=origin):
                status, body, _ = self.raw_post(headers=(("Origin", origin),))
                self.assertEqual(status, 403, body)

    def test_rejects_malformed_and_duplicate_authorization_fields(self):
        self.start()
        bearer = f"Bearer {ACTION_TOKEN}"
        for values in (
            (), ("Basic " + ACTION_TOKEN,), ("Bearer",), ("Bearer  " + ACTION_TOKEN,),
            (bearer + " extra",), (f"{bearer}, {bearer}",),
            (bearer, bearer), (bearer, f"Bearer {DIAGNOSTIC_TOKEN}"),
            (f"Bearer {DIAGNOSTIC_TOKEN}", bearer),
        ):
            with self.subTest(authorization=values):
                status, body, headers = self.raw_post(authorization=values)
                self.assertEqual(status, 401, body)
                self.assertTrue(headers.get("www-authenticate", "").lower().startswith("bearer"))
                self.assert_redacted(body)

    def test_rejects_all_query_strings_without_reflecting_credentials(self):
        self.start()
        for path in ("/mcp?", f"/mcp?source={PRIVATE}", f"/mcp?token={ACTION_TOKEN}"):
            with self.subTest(path=path):
                status, body, headers = self.raw_post(path=path)
                self.assertEqual(status, 400, body)
                self.assertNotIn("location", headers)
                self.assert_redacted(body)

    def test_request_ceiling_applies_to_fixed_length_and_chunked_bodies(self):
        self.start()
        body = LIST_BODY.ljust(MAX_BODY, b" ")
        for chunked in (False, True):
            with self.subTest(chunked=chunked):
                status, reply, _ = self.raw_post(body, chunked=chunked)
                self.assertEqual(status, 200, reply)
                status, reply, _ = self.raw_post(body + b" ", chunked=chunked)
                self.assertEqual(status, 413, reply)
                self.assert_redacted(reply)
        self.assertEqual(self.raw_post()[0], 200)

    def test_malformed_body_and_invalid_tool_arguments_are_not_echoed(self):
        self.start(f'allow = ["{ADVISORY}"]\n')
        invalid_json = f'{{"jsonrpc":"2.0","id":9,"method":"{PRIVATE}"'.encode()
        invalid_rpc = json.dumps({"jsonrpc": PRIVATE, **LIST}).encode()
        for payload in (invalid_json, invalid_rpc):
            status, reply, _ = self.raw_post(payload)
            self.assertEqual(status, 400, reply)
            self.assert_redacted(reply)

        payload = json.dumps({
            "jsonrpc": "2.0", "id": 9, "method": "tools/call",
            "params": {"name": ADVISORY, "arguments": {"target_id": PRIVATE}},
        }).encode()
        status, reply, _ = self.raw_post(payload)
        self.assertEqual(status, 200, reply)
        result = json.loads(reply)
        self.assertTrue("error" in result or result.get("result", {}).get("isError"), result)
        self.assert_redacted(reply)

    def test_rejects_reuse_of_provider_credential_as_owner_bearer(self):
        upstream = self.mock_provider()
        key_file = self.secret_file("sonarr.key", PROVIDER_KEY)
        config = self.config([OPERATION], sonarr={"url": upstream.url, "api_key_file": key_file})
        self.start(config)
        self.stop()
        self.secret_file(key_file, ACTION_TOKEN)
        result = subprocess.run(
            [self.binary, "--actions"], env=self.environment(config), cwd=self.home,
            stdin=subprocess.DEVNULL, capture_output=True, timeout=10,
        )
        self.assertGreater(result.returncode, 0)
        self.assertIn(b"invalid HTTP credential", result.stderr)
        self.assert_redacted(result.stderr)
        self.assertEqual(result.stdout, b"")
        self.assertEqual(upstream.requests, [])

    def test_action_and_diagnostic_modes_isolate_routes_even_with_the_same_provider(self):
        upstream = self.mock_provider()
        key_file = self.secret_file("sonarr.key", PROVIDER_KEY)
        self.start(self.config([OPERATION], sonarr={"url": upstream.url, "api_key_file": key_file}))
        names = {tool["name"] for tool in self.request("tools/list", {})["tools"]}
        self.assertIn(OPERATION, names)
        self.assertIn("action_execute", names)
        for name in ("media_diagnostics", "sonarr_queue", "action_approve"):
            self.assertNotIn(name, names)
            response = self.exchange("tools/call", {"name": name, "arguments": {}})
            self.assertIn("error", response)
        self.assertEqual(self.send(LIST, token=DIAGNOSTIC_TOKEN)[0], 401)

        self.stop()
        self.launch(("--http",), {
            "HOME": str(self.home), "MEDIA_MCP_BIND": self.bind,
            "MEDIA_MCP_HTTP_TOKEN": DIAGNOSTIC_TOKEN,
            "SONARR_URL": upstream.url, "SONARR_TOKEN": PROVIDER_KEY,
        }, token=DIAGNOSTIC_TOKEN)
        self.assertEqual(self.send(LIST, token=ACTION_TOKEN)[0], 401)
        names = {tool["name"] for tool in self.request("tools/list", {})["tools"]}
        self.assertIn("sonarr_queue", names)
        for name in (OPERATION, "action_catalogue", "action_execute"):
            self.assertNotIn(name, names)
            response = self.exchange("tools/call", {"name": name, "arguments": {}})
            self.assertIn("error", response)
        self.assertEqual(upstream.requests, [])
