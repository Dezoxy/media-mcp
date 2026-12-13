#!/usr/bin/env python3
"""Verify the image version and read-only MCP protocol in an isolated container."""

import argparse
import json
import queue
import re
import subprocess
import threading
import uuid

TOOLS = {
    "media_status",
    "media_versions",
    "media_connectivity",
    "media_diagnostics",
    "media_integrations",
    "media_capabilities",
    "flodni_status",
    "flodni_sessions",
    "flodni_library_audit",
    "flodni_torrent_health",
}
PROTOCOL = "2025-11-25"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def docker(*args):
    return subprocess.run(
        ["docker", *args], check=True, capture_output=True, text=True, timeout=30
    ).stdout


def run_command(name):
    return [
        "docker", "run", "--rm", "--pull=never", "--name", name,
        "--read-only", "--cap-drop=ALL", "--security-opt=no-new-privileges",
        "--network=none",
    ]


def cleanup(name):
    subprocess.run(
        ["docker", "rm", "-f", name],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=10,
        check=False,
    )


def verify_version(image, tag):
    name = f"media-mcp-version-{uuid.uuid4()}"
    try:
        version = docker(*run_command(name)[1:], image, "--version")
        require(version in (tag, f"{tag}\n"), "unexpected --version output")
    finally:
        cleanup(name)


def verify_mcp(image, tag):
    name = f"media-mcp-smoke-{uuid.uuid4()}"
    command = run_command(name) + [
        "-i", "-e", "FLODNI_URL=http://127.0.0.1:9",
        "-e", "FLODNI_TOKEN=synthetic-smoke-token", image,
    ]
    process = subprocess.Popen(
        command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, text=True,
    )
    lines = queue.Queue()

    def read():
        try:
            for line in process.stdout:
                lines.put(line)
        finally:
            lines.put(None)

    reader = threading.Thread(target=read, daemon=True)
    reader.start()

    def send(message):
        process.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
        process.stdin.flush()

    def call(request_id, method, params):
        send({"id": request_id, "method": method, "params": params})
        try:
            line = lines.get(timeout=15)
        except queue.Empty as exc:
            raise RuntimeError(f"MCP {method} timed out") from exc
        require(line is not None, f"MCP output closed during {method}")
        response = json.loads(line)
        require(response.get("jsonrpc") == "2.0", f"invalid MCP version during {method}")
        require(response.get("id") == request_id, f"invalid response ID during {method}")
        require("result" in response, f"MCP {method} failed")
        return response["result"]

    try:
        info = call(1, "initialize", {
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": "container-smoke", "version": "1"},
        })
        require(info["protocolVersion"] == PROTOCOL, "protocol negotiation failed")
        require(info["serverInfo"]["version"] == tag, "unexpected MCP server version")
        send({"method": "notifications/initialized"})
        tools = call(2, "tools/list", {})["tools"]
        require({tool["name"] for tool in tools} == TOOLS, "unexpected MCP tool list")
        require(
            all(tool["annotations"]["readOnlyHint"] is True for tool in tools),
            "MCP tools must declare read-only behavior",
        )
        process.stdin.close()
        require(process.wait(timeout=10) == 0, "container did not exit cleanly")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)
        reader.join(timeout=5)
        process.stdout.close()
        process.stdin.close()
        cleanup(name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", help="locally built or pulled image")
    parser.add_argument("tag", help="expected version printed and advertised by the server")
    args = parser.parse_args()
    require(not args.image.startswith("-"), "invalid image reference")
    user = docker("image", "inspect", "--format", "{{.Config.User}}", args.image).strip()
    require(
        re.fullmatch(r"[0-9]+(?::[0-9]+)?", user) and int(user.split(":")[0]) > 0,
        "image must declare a numeric non-root UID",
    )
    verify_version(args.image, args.tag)
    verify_mcp(args.image, args.tag)
    print(f"{args.image}: {args.tag}, UID {user}, MCP smoke tests passed")


if __name__ == "__main__":
    main()
