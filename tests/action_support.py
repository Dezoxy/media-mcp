"""Launch an isolated Media MCP process and call it over Streamable HTTP."""

import http.client
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import unittest

ACTION_TOKEN = "synthetic-actions-credential-for-tests_01"
PROTOCOL = "2025-11-25"


@unittest.skipUnless(os.environ.get("MEDIA_MCP_BIN"), "set MEDIA_MCP_BIN to enable")
class MediaActionsProcess(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.home.chmod(0o700)
        self.config_path = self.home / "actions.toml"
        self.binary = Path(os.environ["MEDIA_MCP_BIN"]).resolve()
        self.process = None
        self.addCleanup(self.stop)
        # Keep the port claimed while subclasses start their fake providers.
        # Linux can otherwise reuse this same port for the next bind to port 0.
        self.reservation = self.enterContext(socket.socket())
        self.reservation.bind(("127.0.0.1", 0))
        self.port = self.reservation.getsockname()[1]
        self.bind = f"127.0.0.1:{self.port}"

    def environment(self, config="allow = []\n"):
        self.config_path.write_text(config, encoding="utf-8")
        self.config_path.chmod(0o600)
        # Some negative startup tests use this environment without launch().
        self.reservation.close()
        return {
            "HOME": str(self.home),
            "MEDIA_MCP_ACTIONS_BIND": self.bind,
            "MEDIA_MCP_ACTIONS_CONFIG": str(self.config_path),
            "MEDIA_MCP_ACTIONS_HTTP_TOKEN": ACTION_TOKEN,
        }

    def start(self, config="allow = []\n", *, extra_environment=None):
        """Start or restart actions while preserving the private working directory."""
        self.stop()
        environment = self.environment(config)
        environment.update(extra_environment or {})
        self.launch(("--actions",), environment)

    def launch(self, args, environment, *, token=ACTION_TOKEN):
        """Start another HTTP mode when a test needs to compare listeners."""
        self.assertIsNone(self.process)
        self.reservation.close()  # Diagnostic launches supply their own environment.
        self.token = token
        self.request_id = 0
        self.process = subprocess.Popen(
            [self.binary, *args],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
            cwd=self.home,
            env=environment,
        )
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if self.process.poll() is not None:
                self.fail(f"MCP exited at startup: {self.stop()}")
            try:
                with socket.create_connection(("127.0.0.1", self.port), timeout=0.1):
                    break
            except OSError:
                time.sleep(0.05)
        else:
            self.fail("HTTP MCP server did not start")
        result = self.request("initialize", {
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": "actions-smoke", "version": "0.1.0"},
        })
        self.assertEqual(result["protocolVersion"], PROTOCOL)
        status, body, _ = self.send({"method": "notifications/initialized"}, token=self.token)
        self.assertEqual(status, 202, body)

    def stop(self):
        if self.process is None:
            return ""
        process, self.process = self.process, None
        if process.poll() is None:
            process.kill()
        _, stderr = process.communicate(timeout=5)
        return stderr

    def send(self, message, *, token=ACTION_TOKEN, path="/mcp"):
        headers = {
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "MCP-Protocol-Version": PROTOCOL,
        }
        if token is not None:
            headers["Authorization"] = f"Bearer {token}"
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            connection.request(
                "POST", path, json.dumps({"jsonrpc": "2.0", **message}), headers
            )
            response = connection.getresponse()
            return response.status, response.read(), {
                name.lower(): value for name, value in response.getheaders()
            }
        finally:
            connection.close()

    def exchange(self, method, params):
        self.request_id += 1
        request_id = self.request_id
        status, body, _ = self.send(
            {"id": request_id, "method": method, "params": params}, token=self.token
        )
        self.assertEqual(status, 200, body)
        response = json.loads(body)
        self.assertEqual(response.get("id"), request_id)
        return response

    def request(self, method, params):
        response = self.exchange(method, params)
        self.assertIn("result", response, response)
        return response["result"]

    def call(self, operation, arguments=None):
        return self.request("tools/call", {
            "name": operation, "arguments": {} if arguments is None else arguments,
        })
