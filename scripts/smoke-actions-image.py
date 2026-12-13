#!/usr/bin/env python3
"""Exercise one synthetic approval in locally available, network-isolated images."""

import argparse
from contextlib import ExitStack
import errno
import http.client
from http.server import BaseHTTPRequestHandler, HTTPServer
import itertools
import json
import os
from pathlib import Path
import pty
import re
import select
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import uuid

USER = "65532:65532"
MARKER_LABEL = "org.opencontainers.image.media-mcp-smoke"
MCP_PORT = 8081
SONARR_PORT = 8989
KEY = "synthetic-sonarr-smoke-key"
TOKEN = "synthetic-actions-smoke-bearer-only-2026"
PROTOCOL = "2025-11-25"
OPERATION = "sonarr_set_episode_monitored"
TARGET = 42
SONARR_ITEM = f"/api/v3/episode/{TARGET}"
SONARR_WRITE = "/api/v3/episode/monitor"
STATE_PATH = "/_synthetic_smoke_state"
FIXTURE_SCRIPT = "/fixture/smoke-actions-image.py"
MCP_BINARY = "/usr/local/bin/media-mcp"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def docker(*args, stdin=None):
    result = subprocess.run(
        ["docker", *args], input=stdin, capture_output=True, text=True, timeout=30
    )
    require(result.returncode == 0, f"docker {args[0]} failed: {result.stderr.strip()}")
    return result.stdout.strip()


def require_local_docker():
    endpoint = os.environ.get("DOCKER_HOST")
    if os.environ.get("DOCKER_CONTEXT") or not endpoint:
        endpoint = docker("context", "inspect", "--format", "{{.Endpoints.docker.Host}}")
    require(endpoint.startswith("unix://"), "use a local Docker Unix socket")


def remove_container(name, marker):
    # Check ownership before removing even though each name is freshly randomized.
    result = subprocess.run(
        ["docker", "inspect", "--type=container", "--format",
         '{{.Id}} {{index .Config.Labels "' + MARKER_LABEL + '"}}', name],
        capture_output=True, text=True, timeout=10,
    )
    if result.returncode != 0:
        return
    fields = result.stdout.split()
    if len(fields) == 2 and fields[1] == marker and re.fullmatch(r"[0-9a-f]{64}", fields[0]):
        docker("rm", "-f", "-v", fields[0])


def launch(name, marker, fixture, network):
    return [
        "run", "-d", "--pull=never", "--name", name, "--user", USER,
        "--label", f"{MARKER_LABEL}={marker}",
        "--read-only", "--cap-drop=ALL", "--security-opt=no-new-privileges",
        "--network", network,
        "--mount", f"type=bind,src={fixture},dst=/fixture,readonly",
    ]


class SyntheticSonarr(BaseHTTPRequestHandler):
    monitored = True
    reads = 0
    writes = 0
    unexpected = 0

    def log_message(self, *_):
        pass

    def reply(self, status, data):
        body = json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        fixture = type(self)
        if self.path == STATE_PATH:
            self.reply(200, {
                "monitored": fixture.monitored, "reads": fixture.reads,
                "writes": fixture.writes, "unexpected": fixture.unexpected,
            })
        elif self.path == SONARR_ITEM and self.headers.get("X-Api-Key") == KEY:
            fixture.reads += 1
            self.reply(200, {
                "id": TARGET, "seriesId": 10, "seasonNumber": 1, "episodeNumber": 2,
                "monitored": fixture.monitored,
            })
        else:
            fixture.unexpected += 1
            self.reply(404, {})

    def do_PUT(self):
        fixture = type(self)
        fixture.writes += 1
        length = self.headers.get("Content-Length", "")
        if (
            self.command != "PUT" or self.path != SONARR_WRITE
            or self.headers.get("X-Api-Key") != KEY
            or not re.fullmatch(r"[0-9]{1,4}", length) or not 1 <= int(length) <= 1024
        ):
            fixture.unexpected += 1
            self.reply(400, {})
            return
        try:
            body = json.loads(self.rfile.read(int(length)))
        except ValueError:
            body = None
        if body != {"episodeIds": [TARGET], "monitored": False}:
            fixture.unexpected += 1
            self.reply(400, {})
            return
        fixture.monitored = False
        self.reply(202, {})

    do_POST = do_PATCH = do_DELETE = do_PUT


def wait_for_fixture():
    deadline = time.monotonic() + 10
    for port in (SONARR_PORT, MCP_PORT):
        while time.monotonic() < deadline:
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                    break
            except OSError:
                time.sleep(0.05)
        else:
            raise RuntimeError(f"synthetic listener on {port} did not start")


def wire(request):
    if request["kind"] == "state":
        port, method, path, body, headers = SONARR_PORT, "GET", STATE_PATH, None, {}
    else:
        port, method, path = MCP_PORT, "POST", "/mcp"
        body = json.dumps({"jsonrpc": "2.0", **request["message"]})
        headers = {
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "MCP-Protocol-Version": PROTOCOL,
        }
        if request.get("authenticated", True):
            headers["Authorization"] = f"Bearer {TOKEN}"
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=8)
    try:
        connection.request(method, path, body, headers)
        response = connection.getresponse()
        raw = response.read(64 * 1024 + 1)
        require(len(raw) <= 64 * 1024, "oversized synthetic response")
        decoded = json.loads(raw) if raw and response.status == 200 else None
        return {"status": response.status, "body": decoded}
    finally:
        connection.close()


def approve(server, plan_id):
    master, slave = pty.openpty()
    process = None
    try:
        with os.fdopen(slave, "rb") as terminal:
            process = subprocess.Popen(
                [
                    "docker", "exec", "-it", "--user", USER,
                    "--env", "MEDIA_MCP_ACTIONS_HTTP_TOKEN=",
                    server, MCP_BINARY, "--approve", plan_id,
                ],
                stdin=terminal, stdout=terminal, stderr=terminal,
            )
        prompt = f"Type approve {plan_id} to confirm or press Enter to cancel: ".encode()
        output = bytearray()
        sent = False
        deadline = time.monotonic() + 10
        while select.select([master], [], [], max(0, deadline - time.monotonic()))[0]:
            try:
                chunk = os.read(master, 4096)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                break
            if not chunk:
                break
            output.extend(chunk)
            require(len(output) <= 16 * 1024, "oversized approval prompt")
            if not sent and prompt in output:
                os.write(master, f"approve {plan_id}\n".encode())
                sent = True
        code = process.wait(timeout=max(0.1, deadline - time.monotonic()))
        require(sent and code == 0 and b"Recorded." in output, "local approval failed")
    finally:
        if process is not None and process.poll() is None:
            process.kill()
            process.wait(timeout=5)
        os.close(master)


def exercise(server, sidecar):
    sidecar_python = ("exec", "-i", sidecar, "python3", "-B", FIXTURE_SCRIPT)
    docker(*sidecar_python, "--wait-inside")
    ids = itertools.count(1)

    def request(kind, **fields):
        value = docker(*sidecar_python, "--request-inside", stdin=json.dumps({"kind": kind, **fields}))
        return json.loads(value)

    def exchange(method, params):
        request_id = next(ids)
        received = request("mcp", message={"id": request_id, "method": method, "params": params})
        require(received["status"] == 200, f"unexpected MCP HTTP status for {method}")
        payload = received["body"]
        require(
            isinstance(payload, dict) and payload.get("id") == request_id
            and payload.get("jsonrpc") == "2.0",
            f"invalid MCP response for {method}",
        )
        return payload

    def call(name, arguments=None, *, denied=False):
        payload = exchange("tools/call", {"name": name, "arguments": arguments or {}})
        result = payload.get("result", {})
        rejected = "error" in payload or result.get("isError") is True
        require(rejected == denied, f"unexpected result for {name}")
        return result.get("structuredContent")

    def provider_state():
        response = request("state")
        require(response["status"] == 200, "synthetic provider status unavailable")
        return response["body"]

    init = {
        "protocolVersion": PROTOCOL, "capabilities": {},
        "clientInfo": {"name": "actions-image-smoke", "version": "1"},
    }
    unauthorized = request("mcp", authenticated=False, message={
        "id": 0, "method": "initialize", "params": init,
    })
    require(unauthorized["status"] == 401, "anonymous access was accepted")
    info = exchange("initialize", init)["result"]
    require(info["protocolVersion"] == PROTOCOL, "protocol negotiation failed")
    notice = request("mcp", message={"method": "notifications/initialized"})
    require(notice["status"] == 202, "initialization notification rejected")
    tools = {item["name"]: item for item in exchange("tools/list", {})["result"]["tools"]}
    require(OPERATION in tools and "action_approve" not in tools, "unexpected actions tool list")

    plan = call(OPERATION, {"target_id": TARGET, "monitored": False})
    plan_id = plan.get("plan_id", "")
    require(
        re.fullmatch(r"[0-9a-f]{32}", plan_id) and plan["state"] == "pending"
        and plan["target_id"] == TARGET and plan["operation"] == OPERATION,
        "unexpected synthetic plan",
    )
    args = {"plan_id": plan_id}
    call("action_approve", args, denied=True)
    call("action_execute", args, denied=True)
    require(call("action_status", args)["state"] == "pending", "MCP changed plan approval")
    require(provider_state()["writes"] == 0, "write before local approval")

    approve(server, plan_id)
    require(call("action_status", args)["state"] == "approved", "local approval not recorded")
    require(provider_state()["writes"] == 0, "local approval made a provider write")
    require(call("action_execute", args)["state"] == "verified", "monitoring change not verified")
    call("action_execute", args, denied=True)
    require(call("action_verify", args)["state"] == "verified", "verification result did not persist")
    require(provider_state() == {
        "monitored": False, "reads": 3, "writes": 1, "unexpected": 0,
    }, "synthetic provider did not observe the expected reads and one exact write")
    require("action_summary" in tools and "action_follow_up" in tools, "missing owner diagnostics")
    follow = call("action_follow_up", args)
    require(follow["repair_confirmed"] is False and follow["executable"] is False,
            "follow-up must remain advisory")
    require(tools["action_summary"]["annotations"]["readOnlyHint"] is True, "summary must be read-only")
    summary = call("action_summary")
    require(
        summary["events_24h"]["by_state"]["verified"] == 1
        and summary["capacity"]["active_dispatches"] == 0
        and plan_id not in json.dumps(summary),
        "unexpected aggregate journal summary",
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", metavar="IMAGE", help="local packaged Media MCP image")
    parser.add_argument("python_image", metavar="LOCAL_PYTHON_IMAGE", help="local Python 3 image")
    args = parser.parse_args()
    require(
        all(image and not image.startswith("-") for image in (args.image, args.python_image)),
        "invalid image reference",
    )
    require_local_docker()
    require(
        docker("image", "inspect", "--format", "{{.Config.User}}", args.image) == USER,
        "packaged Media MCP image must declare UID and GID 65532",
    )
    for image in (args.image, args.python_image):
        volumes = docker("image", "inspect", "--format", "{{json .Config.Volumes}}", image)
        require(not json.loads(volumes), "smoke images must not declare writable volumes")

    marker = uuid.uuid4().hex
    server, sidecar = f"media-actions-{marker}", f"media-actions-fixture-{marker}"
    with ExitStack() as cleanup:
        temp = cleanup.enter_context(tempfile.TemporaryDirectory(prefix="media-actions-smoke-", dir="/tmp"))
        fixture = Path(temp).resolve()
        # Container users must be able to read these synthetic, read-only files.
        fixture.chmod(0o755)
        (fixture / "actions.toml").write_text(
            f'allow = ["{OPERATION}"]\nstate_dir = "/journal/state"\n'
            f'[providers.sonarr]\nurl = "http://127.0.0.1:{SONARR_PORT}"\n'
            'api_key_file = "sonarr.key"\n', encoding="utf-8",
        )
        (fixture / "sonarr.key").write_text(f"{KEY}\n", encoding="utf-8")
        shutil.copyfile(__file__, fixture / "smoke-actions-image.py")
        for file in fixture.iterdir():
            file.chmod(0o444)

        cleanup.callback(remove_container, server, marker)
        docker(*launch(server, marker, fixture, "none"),
               "--tmpfs", "/journal:rw,noexec,nosuid,nodev,size=16m,mode=0700,uid=65532,gid=65532",
               "-e", "MEDIA_MCP_ACTIONS_CONFIG=/fixture/actions.toml",
               "-e", f"MEDIA_MCP_ACTIONS_BIND=127.0.0.1:{MCP_PORT}",
               "-e", f"MEDIA_MCP_ACTIONS_HTTP_TOKEN={TOKEN}", args.image, "--actions")
        cleanup.callback(remove_container, sidecar, marker)
        docker(*launch(sidecar, marker, fixture, f"container:{server}"),
               "--entrypoint=python3", args.python_image, "-B", FIXTURE_SCRIPT, "--serve-inside")
        exercise(server, sidecar)
    print("Packaged actions smoke passed for one synthetic Sonarr update.")


if __name__ == "__main__":
    if sys.argv[1:] == ["--serve-inside"]:
        with HTTPServer(("127.0.0.1", SONARR_PORT), SyntheticSonarr) as server:
            server.serve_forever()
    elif sys.argv[1:] == ["--wait-inside"]:
        wait_for_fixture()
    elif sys.argv[1:] == ["--request-inside"]:
        print(json.dumps(wire(json.load(sys.stdin))))
    else:
        main()
