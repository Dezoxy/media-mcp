"""Synthetic provider and local owner terminal fixtures for action tests."""

from contextlib import ExitStack
import errno
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
import pty
import select
import subprocess
import termios
import threading
import time
from typing import NamedTuple
from urllib.parse import parse_qs, urlsplit

from action_support import MediaActionsProcess


class ProviderRequest(NamedTuple):
    method: str
    path: str
    query: dict
    headers: dict
    body: bytes

    def json(self):
        return json.loads(self.body)


class ProviderResponse(NamedTuple):
    status: int
    payload: object
    headers: dict | None = None


class MockProvider:
    def __init__(self, respond):
        self.respond = respond
        self.requests = []

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(handler):
                path = urlsplit(handler.path)
                request = ProviderRequest(
                    handler.command,
                    path.path,
                    parse_qs(path.query, keep_blank_values=True),
                    {key.lower(): value for key, value in handler.headers.items()},
                    handler.rfile.read(int(handler.headers.get("Content-Length", 0))),
                )
                self.requests.append(request)
                response = self.respond(request) if self.respond else None
                if response is None:
                    handler.close_connection = True
                    return
                if isinstance(response.payload, bytes):
                    body, mime = response.payload, "text/plain"
                else:
                    body = json.dumps(response.payload).encode() if response.payload is not None else b""
                    mime = "application/json"
                handler.send_response(response.status)
                handler.send_header("Content-Type", mime)
                handler.send_header("Content-Length", str(len(body)))
                for key, value in (response.headers or {}).items():
                    handler.send_header(key, value)
                try:
                    handler.end_headers()
                    handler.wfile.write(body)
                except (BrokenPipeError, ConnectionResetError):
                    pass

            do_HEAD = do_POST = do_PUT = do_PATCH = do_DELETE = do_GET

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_port}"
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(5)


class ActionServer(MediaActionsProcess):
    def setUp(self):
        super().setUp()
        self.state = self.home / "state"
        self.state.mkdir(mode=0o700)
        self.journal = self.state / "actions.sqlite3"

    def mock_provider(self, handler=None):
        provider = MockProvider(handler)
        self.addCleanup(provider.close)
        return provider

    def secret_file(self, name, value):
        destination = self.home / name
        destination.write_text(value + "\n", encoding="utf-8")
        destination.chmod(0o600)
        return name

    def config(self, operations, **providers):
        lines = [f"allow = {json.dumps(operations)}", 'state_dir = "state"']
        for name, fields in providers.items():
            lines.append(f"[providers.{name}]")
            lines.extend(f"{key} = {json.dumps(value)}" for key, value in fields.items())
        return "\n".join(lines) + "\n"

    def local(self, command, plan_id, *, confirmation=None, tty=True):
        args = [self.binary, f"--{command}", plan_id]
        environment = {"MEDIA_MCP_ACTIONS_CONFIG": str(self.config_path)}
        line = confirmation if confirmation is not None else f"{command} {plan_id}"
        if not tty:
            result = subprocess.run(
                args, input=line + "\n", stderr=subprocess.STDOUT, stdout=subprocess.PIPE,
                text=True, timeout=5, cwd=self.home, env=environment,
            )
            return result.returncode, result.stdout

        with ExitStack() as cleanup:
            master, slave = pty.openpty()
            cleanup.callback(os.close, master)
            try:
                settings = termios.tcgetattr(slave)
                settings[3] &= ~termios.ECHO
                termios.tcsetattr(slave, termios.TCSANOW, settings)
                process = subprocess.Popen(
                    args, stdin=slave, stdout=slave, stderr=slave, cwd=self.home, env=environment,
                )
            finally:
                os.close(slave)
            cleanup.callback(process.wait, timeout=5)
            cleanup.callback(process.kill)
            try:
                os.write(master, (line + "\n").encode())
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
            output = bytearray()
            deadline = time.monotonic() + 5
            while select.select([master], [], [], max(0, deadline - time.monotonic()))[0]:
                try:
                    chunk = os.read(master, 8192)
                except OSError as error:
                    if error.errno != errno.EIO:
                        raise
                    break
                if not chunk:
                    break
                output.extend(chunk)
            return process.wait(timeout=max(0.1, deadline - time.monotonic())), output.decode()
