#!/usr/bin/env python3
"""Exercise the upstream recovery helper with disposable Linux files and Arr responses."""

import argparse
import fcntl
import hashlib
import http.client
import json
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

IMAGE = "python:3.14-slim-bookworm@sha256:b295aff0442bf828c71e01c8e6f4eab2076635fd84acc31099132efda6baffb7"
KEY = "synthetic-recovery-credential-0000000000"
ARR_KEY = "synthetic-arr-credential"
RECORDED_SIZE = 10000
REPLACEMENT = "/cloud/virtual/synthetic/replacement.mkv"
LINK = "/cloud/virtual/synthetic/original.mkv"
UID = 65534


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


def make_snapshot(root):
    entries = []
    items = {}
    files = {}
    for entry_id in range(1, 5):
        movie_id, file_id = 100 + entry_id, 200 + entry_id
        path = f"/media/movie-{entry_id}.mkv"
        item = {
            "id": movie_id,
            "title": f"Fixture {entry_id}",
            "path": "/media",
            "tmdbId": 300 + entry_id,
            "hasFile": True,
            "movieFile": {"id": file_id},
        }
        file = {"id": file_id, "movieId": movie_id, "size": RECORDED_SIZE, "path": path}
        items[movie_id] = item
        files[file_id] = file
        metadata = json.dumps({"item": item, "file": file, "link": LINK}).encode()
        snapshot_entry = root / str(entry_id)
        snapshot_entry.mkdir()
        (snapshot_entry / "metadata.json").write_bytes(metadata)
        entry = {
            "id": entry_id,
            "media_type": "movie",
            "arr_id": movie_id,
            "file_id": file_id,
            "relative_path": Path(path).name,
            "arr_path": path,
            "size": RECORDED_SIZE,
            "metadata_sha256": hashlib.sha256(metadata).hexdigest(),
            "metadata_size": len(metadata),
            "link": LINK,
        }
        if entry_id == 2:
            entry.update(
                release_id=42,
                release_link=REPLACEMENT,
            )
        entries.append(entry)
    (root / "entries.json").write_text(json.dumps(entries))
    (root / "arr.json").write_text(json.dumps({"items": items, "files": files}))


class Arr(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def send_json(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.headers.get("X-Api-Key") != ARR_KEY:
            self.send_json(401, {})
            return
        resource, _, item_id = self.path.rpartition("/")
        records = {"/api/v3/movie": self.server.items, "/api/v3/moviefile": self.server.files}
        row = records.get(resource, {}).get(item_id)
        self.send_json(200 if row else 404, row or {})

    def reject_mutation(self):
        self.server.mutations.append((self.command, self.path))
        self.send_json(405, {})

    do_DELETE = do_POST = do_PUT = do_PATCH = reject_mutation


def request(endpoint, body, key=KEY, version="v2"):
    conn = http.client.HTTPConnection("127.0.0.1", 8097, timeout=5)
    try:
        conn.request("POST", f"/{version}/{endpoint}", json.dumps(body), {"X-Api-Key": key})
        response = conn.getresponse()
        return response.status, json.loads(response.read())
    finally:
        conn.close()


def start_helper():
    process = subprocess.Popen(
        [sys.executable, "/fixture/helper.py"], user=UID, group=UID, extra_groups=[],
    )
    try:
        for _ in range(100):
            check(process.poll() is None, "recovery helper exited during startup")
            try:
                request("delete/preview", {"id": 0})
                return process
            except ConnectionRefusedError:
                time.sleep(0.05)
        raise RuntimeError("recovery helper did not start")
    except BaseException:
        stop_helper(process)
        raise


def stop_helper(process):
    process.kill()
    process.wait(timeout=5)


def preview(action, body):
    status, report = request(action + "/preview", body)
    check(
        status == 200 and report["link_verified"] and report["metadata_verified"]
        and report["replacement_link_verified"] is (action == "replace")
        and report["remove_record"] is False and "offline_verified" not in report,
        f"{action} preview failed: {status} {report}",
    )
    return report["revision"]


def completed(action, body, revision):
    status, report = request(action, {**body, "revision": revision})
    check(status == 200 and report["status"] == "completed", f"{action} failed: {status} {report}")


def blocked(endpoint, body, key=KEY, version="v2"):
    status, response = request(endpoint, body, key, version)
    check(
        status == 409 and response == {"error": "operation blocked or unresolved"},
        f"{endpoint} was not blocked: {status} {response}",
    )


def exercise(arr, library, exchange, lock_file):
    delete = {"id": 1}
    live = library / "movie-1.mkv"
    initial = live.lstat().st_ino
    blocked("delete/preview", delete, key="incorrect")
    blocked("delete/preview", {"id": 999})
    with lock_file.open("rb") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        blocked("delete/preview", delete)

    blocked("delete/preview", delete, version="v1")
    blocked("replace/preview", {"id": 2, "release_id": 42}, version="v1")
    for value in (True, False, None):
        blocked("delete/preview", {**delete, "remove_record": value})
    revision = preview("delete", delete)
    blocked("delete", {**delete, "remove_record": False, "revision": revision})
    blocked("delete", {**delete, "revision": revision}, version="v1")
    blocked("delete", {**delete, "revision": "wrong"})
    arr.items["101"]["title"] = "Changed since preview"
    blocked("delete", {**delete, "revision": revision})
    check(live.readlink() == Path(LINK), "blocked requests changed the live link")
    check(not (exchange / "1.claimed").exists() and not arr.mutations, "blocked requests wrote state")

    revision = preview("delete", delete)
    completed("delete", delete, revision)
    removed = exchange / "1.removed"
    check(not live.exists() and not live.is_symlink(), "deletion left the live link in place")
    check(removed.readlink() == Path(LINK) and removed.lstat().st_ino == initial, "quarantine lost the link")
    check("101" in arr.items and "201" in arr.files, "quarantine changed Arr records")
    blocked("delete", {**delete, "revision": revision})

    replace = {"id": 2, "release_id": 42}
    live = library / "movie-2.mkv"
    incoming = exchange / "2-42.ready"
    previous_inode = live.lstat().st_ino
    replacement_inode = incoming.lstat().st_ino
    blocked("replace/preview", {"id": 2, "release_id": 43})
    revision = preview("replace", replace)
    completed("replace", replace, revision)
    check(live.readlink() == Path(REPLACEMENT) and live.lstat().st_ino == replacement_inode,
          "replacement link was not installed")
    check(
        incoming.readlink() == Path(LINK) and incoming.lstat().st_ino == previous_inode,
        "replacement did not preserve the old link",
    )
    for entry_id in (1, 2):
        receipt = json.loads((exchange / f"{entry_id}.claimed").read_text())
        completion = (exchange / f"{entry_id}.completed").read_text()
        metadata = Path(f"/snapshot/{receipt['metadata_path']}")
        check(receipt["revision"] == completion, "claim and completion disagree")
        check(hashlib.sha256(metadata.read_bytes()).hexdigest() == receipt["metadata_sha256"],
              "claim lost the saved metadata reference")

    arr.files["204"]["size"] += 1
    blocked("delete/preview", {"id": 4})
    check((library / "movie-4.mkv").readlink() == Path(LINK), "mismatched Arr state changed the link")

    live = library / "movie-3.mkv"
    original_link = exchange / "fixture-link"
    live.rename(original_link)
    live.symlink_to("/synthetic-unexpected-target")
    blocked("delete/preview", {"id": 3})
    live.unlink()
    original_link.rename(live)
    check(not arr.mutations, f"helper sent unexpected Arr writes: {arr.mutations}")


def inside_container():
    library = Path("/library")
    exchange = library / ".media-recovery"
    exchange.mkdir(mode=0o700)
    for entry in json.loads(Path("/snapshot/entries.json").read_text()):
        (library / entry["relative_path"]).symlink_to(LINK)
    (exchange / "2-42.ready").symlink_to(REPLACEMENT)
    for path in (library, exchange):
        shutil.chown(path, user=UID, group=UID)
    secrets = Path("/run/secrets")
    secrets.mkdir()
    (secrets / "recovery").write_text(KEY)
    (secrets / "radarr").write_text(ARR_KEY)
    lock_file = Path("/run/locks/media-stack.lock")
    lock_file.parent.mkdir()
    lock_file.touch()
    manifest = Path("/etc/media-recovery/entries.json")
    manifest.parent.mkdir()
    manifest.symlink_to("/snapshot/entries.json")

    with HTTPServer(("127.0.0.1", 7878), Arr) as arr:
        records = json.loads(Path("/snapshot/arr.json").read_text())
        arr.items, arr.files, arr.mutations = records["items"], records["files"], []
        serving = threading.Thread(target=arr.serve_forever, daemon=True)
        serving.start()
        try:
            process = start_helper()
            try:
                exercise(arr, library, exchange, lock_file)
            finally:
                stop_helper(process)
            process = start_helper()
            try:
                blocked("delete/preview", {"id": 1})
                blocked("replace/preview", {"id": 2, "release_id": 42})
                preview("delete", {"id": 3})
                arr.files["204"]["size"] -= 1
                preview("delete", {"id": 4})
            finally:
                stop_helper(process)
        finally:
            arr.shutdown()
            serving.join()
    print("Media recovery fixture passed: delete, replace, blocked requests, and durable claims")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--helper", type=Path,
        default=Path(__file__).resolve().parents[1] / "providers/recovery/helper.py",
        help="recovery helper to exercise",
    )
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="media-recovery-fixture-") as temp:
        fixture = Path(temp)
        fixture.chmod(0o755)
        snapshot = fixture / "snapshot"
        snapshot.mkdir()
        make_snapshot(snapshot)
        shutil.copyfile(args.helper, fixture / "helper.py")
        shutil.copyfile(__file__, fixture / "check.py")
        subprocess.run(
            [
                "docker", "run", "--rm", "--network", "none", "--add-host", "radarr:127.0.0.1",
                "--tmpfs", "/library:rw,nosuid,nodev,noexec",
                "--mount", f"type=bind,source={fixture},target=/fixture,readonly",
                "--mount", f"type=bind,source={snapshot},target=/snapshot,readonly",
                IMAGE, "python", "/fixture/check.py", "--inside-container",
            ],
            check=True,
        )


if __name__ == "__main__":
    if sys.argv[1:] == ["--inside-container"]:
        inside_container()
    else:
        main()
