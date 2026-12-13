"""Verify the opt-in actions listener with a synthetic local process."""

import json
import subprocess

from action_support import ACTION_TOKEN, MediaActionsProcess

CATALOGUE = "action_catalogue"
PLEX = "plex_stop_session"
WIZARR = "wizarr_create_invitation"
FLODNI = "flodni_evict_cache_item"
DIAGNOSTIC_TOKEN = "synthetic-diagnostics-credential-tests_01"
FLODNI_TOKEN = "synthetic-flodni-credential-tests_01"
PRIVATE = "synthetic-private-input-tests_01"


class MediaActions(MediaActionsProcess):
    def diagnostic_environment(self):
        config = self.home / "diagnostics.toml"
        config.write_text("[integrations]\n", encoding="utf-8")
        return {
            "HOME": str(self.home),
            "MEDIA_MCP_BIND": self.bind,
            "MEDIA_MCP_CONFIG": str(config),
            "MEDIA_MCP_HTTP_TOKEN": DIAGNOSTIC_TOKEN,
            "FLODNI_URL": f"http://{self.bind}",
            "FLODNI_TOKEN": FLODNI_TOKEN,
        }

    def assert_redacted(self, wire, *markers):
        for marker in (
            ACTION_TOKEN, DIAGNOSTIC_TOKEN, FLODNI_TOKEN, PRIVATE, str(self.home), *markers,
        ):
            self.assertNotIn(marker, wire)

    def assert_rejected_start(self, args, environment, *markers):
        result = subprocess.run(
            [self.binary, *args],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=10,
            cwd=self.home,
            env=environment,
        )
        self.assertGreater(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertTrue(result.stderr)
        self.assert_redacted(result.stderr, *markers)

    def assert_tool_unavailable(self, name):
        response = self.exchange("tools/call", {"name": name, "arguments": {"target_id": 42}})
        self.assertIn("error", response, response)
        self.assert_redacted(json.dumps(response))

    def assert_only_tools(self, *operations):
        definitions = self.request("tools/list", {})["tools"]
        self.assertCountEqual([tool["name"] for tool in definitions], [CATALOGUE, *operations])
        report = self.call(CATALOGUE)
        self.assertFalse(report.get("isError"), report)
        self.assert_redacted(json.dumps(report))
        entries = report["structuredContent"]["operations"]
        self.assertCountEqual([entry["name"] for entry in entries], operations)
        for entry in entries:
            self.assertEqual(entry["risk"], "L3")
            self.assertIs(entry["executable"], False)
            self.assertNotIn("id", entry)
            self.assertNotIn("plan_id", entry)
        return {tool["name"]: tool for tool in definitions}

    def test_explicit_allowlist_controls_discovery_and_dispatch_across_restarts(self):
        self.start(f'allow = ["{PLEX}", "{WIZARR}"]\n')
        definitions = self.assert_only_tools(PLEX, WIZARR)
        for operation, target in ((PLEX, 1), (WIZARR, 2**31 - 1)):
            with self.subTest(operation=operation):
                schema = definitions[operation]["inputSchema"]
                self.assertEqual(schema["required"], ["target_id"])
                self.assertEqual(set(schema["properties"]), {"target_id"})
                response = self.call(operation, {"target_id": target})
                self.assertFalse(response.get("isError"), response)
                self.assert_redacted(json.dumps(response))
                report = response["structuredContent"]
                self.assertEqual(report["operation"], operation)
                self.assertEqual(report["target_id"], target)
                self.assertEqual(report["risk"], "L3")
                self.assertIs(report["executable"], False)
                self.assertNotIn("id", report)
                self.assertNotIn("plan_id", report)

        self.assert_tool_unavailable(FLODNI)
        self.start("")
        self.assert_only_tools()
        self.assert_tool_unavailable(PLEX)

    def test_action_arguments_are_strict_and_errors_are_redacted(self):
        self.start(f'allow = ["{PLEX}"]\n')
        for arguments in (
            {},
            {"target_id": 0},
            {"target_id": -1},
            {"target_id": 2**31},
            {"target_id": True},
            {"target_id": 1.0},
            {"target_id": "42"},
            {"target_id": PRIVATE},
            {"target_id": 42, "confirmation": True},
            {"target_id": 42, PRIVATE: PRIVATE},
        ):
            with self.subTest(arguments=arguments):
                response = self.exchange("tools/call", {"name": PLEX, "arguments": arguments})
                self.assertTrue(
                    "error" in response or response.get("result", {}).get("isError"), response
                )
                self.assert_redacted(json.dumps(response))

    def test_actions_listener_has_no_diagnostic_approval_or_execution_tools(self):
        self.start(f'allow = ["{PLEX}"]\n')
        self.assert_only_tools(PLEX)
        for name in (
            "media_diagnostics", "plex_sessions", "action_approve", "action_execute", PRIVATE,
        ):
            with self.subTest(name=name):
                self.assert_tool_unavailable(name)

    def test_authentication_requires_the_actions_token(self):
        self.start()
        message = {"id": 10, "method": "tools/list", "params": {}}
        for token in (None, "incorrect", DIAGNOSTIC_TOKEN):
            with self.subTest(token=token):
                status, body, headers = self.send(message, token=token)
                self.assertEqual(status, 401, body)
                self.assertTrue(headers.get("www-authenticate", "").lower().startswith("bearer"))
                self.assert_redacted(body.decode())
        status, _, _ = self.send(message, path="/mcp/")
        self.assertEqual(status, 404)

    def test_diagnostics_listener_refuses_the_actions_token_and_has_no_actions(self):
        self.launch(("--http",), self.diagnostic_environment(), token=DIAGNOSTIC_TOKEN)
        status, body, _ = self.send({"id": 10, "method": "tools/list", "params": {}})
        self.assertEqual(status, 401, body)
        tools = {tool["name"] for tool in self.request("tools/list", {})["tools"]}
        self.assertIn("media_diagnostics", tools)
        for name in (CATALOGUE, PLEX):
            with self.subTest(name=name):
                self.assertNotIn(name, tools)
                self.assert_tool_unavailable(name)

    def test_actions_reject_missing_and_invalid_token(self):
        environment = self.environment()
        key = "MEDIA_MCP_ACTIONS_HTTP_TOKEN"
        del environment[key]
        self.assert_rejected_start(("--actions",), environment)
        for token in ("short-secret", "x" * 257, "x" * 32 + "+"):
            with self.subTest(length=len(token)):
                self.assert_rejected_start(("--actions",), {**environment, key: token}, token)

    def test_actions_reject_external_and_zero_port_bind(self):
        for bind in (f"0.0.0.0:{self.port}", "127.0.0.1:0"):
            with self.subTest(bind=bind):
                environment = {**self.environment(), "MEDIA_MCP_ACTIONS_BIND": bind}
                self.assert_rejected_start(("--actions",), environment)

    def test_actions_require_readable_config_and_reject_invalid_policy(self):
        environment = self.environment()
        del environment["MEDIA_MCP_ACTIONS_CONFIG"]
        self.assert_rejected_start(("--actions",), environment)
        missing_path = str(self.home / PRIVATE)
        self.assert_rejected_start(("--actions",), {
            **environment, "MEDIA_MCP_ACTIONS_CONFIG": missing_path,
        }, missing_path)
        for config in (
            f'allow = ["{PRIVATE}"]\n',
            f'allow = ["{PLEX}", "{PLEX}"]\n',
            f'allow = []\n{PRIVATE} = true\n',
            f'allow = "{PRIVATE}"\n',
        ):
            with self.subTest(config=config):
                self.assert_rejected_start(("--actions",), self.environment(config))

    def test_modes_reject_the_other_modes_environment(self):
        actions = self.environment()
        diagnostics = self.diagnostic_environment()
        for key, value in diagnostics.items():
            if key != "HOME":
                with self.subTest(mode="actions", key=key):
                    self.assert_rejected_start(("--actions",), {**actions, key: value})

        for key, value in actions.items():
            if not key.startswith("MEDIA_MCP_ACTIONS_"):
                continue
            for args in ((), ("--http",)):
                with self.subTest(mode=args, key=key):
                    self.assert_rejected_start(args, {**diagnostics, key: value})
