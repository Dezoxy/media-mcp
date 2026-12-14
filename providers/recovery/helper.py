"""Loopback-only Linux sidecar for operator-enrolled recovery entries.

Run under a dedicated unprivileged account. The metadata snapshot and enrollment
manifest must be immutable for the lifetime of the process. The library and
exchange directories are exclusively writable by this helper during cutover.
"""
import ctypes
import fcntl
import hashlib
import hmac
import http.client
import json
import os
import stat
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path


def require(condition):
    if not condition:
        raise ValueError("unconfirmed recovery evidence")


def positive(value):
    require(type(value) is int and 0 < value <= 2147483647)
    return value


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def child(root, relative):
    require(isinstance(relative, str) and relative and not relative.startswith("/"))
    path = root
    for part in relative.split("/"):
        require(part not in ("", ".", "..") and "\\" not in part)
        require(not path.is_symlink() and path.is_dir())
        path = path / part
    return path


def virtual_target(target, suffix):
    require(isinstance(target, str) and target.startswith("/cloud/virtual/"))
    require(all(part not in ("", ".", "..") and "\\" not in part and "\0" not in part
                for part in target.split("/")[1:]))
    require(Path(target).suffix.lower() == suffix)
    return target


def verified_link(path, target):
    info = path.lstat()
    require(stat.S_ISLNK(info.st_mode) and info.st_nlink == 1)
    before = stamp(path)
    require(os.readlink(path) == target and stamp(path) == before)
    return before


def stamp(path):
    info = path.lstat()
    return [info.st_dev, info.st_ino, info.st_size, info.st_ctime_ns, info.st_mtime_ns]


def verified_file(path, expected, size):
    require(stat.S_ISREG(path.lstat().st_mode) and size > 0)
    before = stamp(path)
    require(before[2] == size and path.stat().st_blocks * 512 >= size)
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW), "rb") as stream:
        require(hashlib.file_digest(stream, "sha256").hexdigest() == expected)
    require(before == stamp(path))
    return before


def readonly(root):
    require(root.is_mount() and os.statvfs(root).f_flag & os.ST_RDONLY)


def sync_dir(directory):
    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def rename(source, target, exchange=False):
    # No emulation on systems lacking these atomic Linux operations.
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.renameat2(-100, os.fsencode(source), -100, os.fsencode(target),
                      2 if exchange else 1) != 0:
        raise OSError("conditional rename failed")
    sync_dir(source.parent)
    sync_dir(target.parent)


def provider(kind, resource):
    app, port = ("radarr", 7878) if kind == "movie" else ("sonarr", 8989)
    key = Path("/run/secrets/" + app).read_text().strip()
    require(key)
    conn = http.client.HTTPConnection(app, port, timeout=2)
    try:
        conn.request("GET", "/api/v3/" + resource, headers={"X-Api-Key": key})
        response = conn.getresponse()
        require(response.status == 200)
        raw = response.read(1048577)
        require(len(raw) <= 1048576)
        return json.loads(raw)
    finally:
        conn.close()


class Entry:
    def __init__(self, manifest, backup, library, exchange):
        readonly(backup)
        self.backup = backup
        self.exchange = exchange
        fields = {"id", "media_type", "arr_id", "file_id", "size", "arr_path", "relative_path",
                  "link", "metadata_size", "metadata_sha256"}
        require(type(manifest) is dict and set(manifest) in (fields, fields | {"release_id", "release_link"}))
        require(type(manifest["size"]) is int and manifest["size"] > 0)
        self.entry = manifest
        self.key = positive(manifest["id"])
        self.kind = manifest["media_type"]
        require(self.kind in ("movie", "episode"))
        self.item = positive(manifest["arr_id"])
        self.file_id = positive(manifest["file_id"])
        relative = manifest["relative_path"]
        require(isinstance(relative, str) and not relative.startswith("."))
        require(manifest["arr_path"] == "/media/" + relative)
        self.live = child(library, relative)
        suffix = self.live.suffix.lower()
        require(suffix in (".mkv", ".mp4"))
        self.link = virtual_target(manifest["link"], suffix)
        self.check_mount()
        self.initial = verified_link(self.live, self.link)
        self.metadata = child(backup, str(self.key) + "/metadata.json")
        metadata_size = positive(manifest["metadata_size"])
        require(metadata_size <= 2097152)
        self.metadata_id = verified_file(self.metadata, manifest["metadata_sha256"], metadata_size)
        doc = json.loads(self.metadata.read_bytes())
        require(type(doc) is dict and set(doc) == {"item", "file", "link"})
        require(doc["item"]["title"] and doc["item"]["path"] if self.kind == "movie" else doc["item"]["title"])
        require(doc["item"]["id"] == self.item and doc["file"]["id"] == self.file_id)
        require(doc["file"]["size"] == manifest["size"] and doc["file"]["path"] == manifest["arr_path"])
        require(doc["link"] == self.link)
        self.doc = doc
        self.release = None
        if "release_id" in manifest:
            self.release = positive(manifest["release_id"])
            self.incoming = exchange / f"{self.key}-{self.release}.ready"
            self.release_link = virtual_target(manifest["release_link"], suffix)
            require(self.release_link != self.link)
            self.incoming_id = verified_link(self.incoming, self.release_link)
        self.receipt = exchange / f"{self.key}.claimed"
        self.completion = exchange / f"{self.key}.completed"
        self.quarantine = exchange / f"{self.key}.removed"

    def check_mount(self):
        require(self.live.parent.resolve() == self.live.parent)
        require(self.exchange.resolve() == self.exchange)
        require(self.live.parent.stat().st_dev == self.exchange.stat().st_dev)

    def check_arr(self):
        item = provider(self.kind, f"{self.kind}/{self.item}")
        file = provider(self.kind, f"{self.kind}file/{self.file_id}")
        require(item["id"] == self.item and item["hasFile"] is True)
        require(file["id"] == self.file_id and file["path"] == self.entry["arr_path"])
        require(file["size"] == self.entry["size"])
        if self.kind == "movie":
            require(file["movieId"] == self.item and item["movieFile"]["id"] == self.file_id)
            require(item["tmdbId"] == self.doc["item"]["tmdbId"])
        else:
            require(item["episodeFileId"] == self.file_id)
            for name in ("seriesId", "seasonNumber", "episodeNumber"):
                require(item[name] == self.doc["item"][name])
            episodes = provider("episode", f"episode?episodeFileId={self.file_id}")
            require(len(episodes) == 1 and episodes[0]["id"] == self.item)
        return digest([item, file])

    def preview(self, action, body):
        require(not any(os.path.lexists(path) for path in (self.receipt, self.completion, self.quarantine)))
        require(positive(body["id"]) == self.key)
        if action == "delete":
            require(set(body) == {"id"})
        else:
            require(action == "replace" and set(body) == {"id", "release_id"})
            require(positive(body["release_id"]) == self.release)
            require(verified_link(self.incoming, self.release_link) == self.incoming_id)
        self.check_mount()
        arr = self.check_arr()
        readonly(self.backup)
        require(stamp(self.metadata) == self.metadata_id)
        require(verified_link(self.live, self.link) == self.initial)
        revision = digest([action, body, self.entry, self.initial, self.metadata_id,
                           getattr(self, "incoming_id", None), arr])
        return {"id": self.key, "arr_id": self.item, "media_type": self.kind, "file_id": self.file_id,
                    "size": self.entry["size"], "link_verified": True, "metadata_verified": True,
                    "replacement_link_verified": action == "replace",
                    "remove_record": False, "release_id": body.get("release_id"),
                    "revision": revision}

    def perform(self, action, body, execute):
        fields = dict(body)
        expected = fields.pop("revision") if execute else None
        report = self.preview(action, fields)
        if not execute:
            return report
        require(report["revision"] == expected)
        # Preserve the claim after every failure. An operator must reconcile it.
        with self.receipt.open("x") as stream:
            json.dump({
                "revision": expected,
                "metadata_path": f"{self.key}/metadata.json",
                "metadata_sha256": self.entry["metadata_sha256"],
            }, stream)
            stream.flush()
            os.fsync(stream.fileno())
        sync_dir(self.exchange)
        require(verified_link(self.live, self.link) == self.initial)
        if action == "replace":
            require(verified_link(self.incoming, self.release_link) == self.incoming_id)
            rename(self.incoming, self.live, exchange=True)
            require(verified_link(self.live, self.release_link)[:3] == self.incoming_id[:3])
            require(verified_link(self.incoming, self.link)[:3] == self.initial[:3])
        else:
            rename(self.live, self.quarantine)
            require(verified_link(self.quarantine, self.link)[:3] == self.initial[:3])
        with self.completion.open("x") as stream:
            stream.write(expected)
            stream.flush()
            os.fsync(stream.fileno())
        sync_dir(self.exchange)
        return dict(report, status="completed")


class Handler(BaseHTTPRequestHandler):
    def setup(self):
        super().setup()
        self.connection.settimeout(4)

    def log_message(self, *_):
        pass

    def dispatch(self, body):
        action, execute = {
            "/v2/delete/preview": ("delete", False), "/v2/delete": ("delete", True),
            "/v2/replace/preview": ("replace", False), "/v2/replace": ("replace", True),
        }[self.path]
        entry = self.server.entries[positive(body["id"])]
        with open("/run/locks/media-stack.lock", "rb") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return entry.perform(action, body, execute)

    def do_POST(self):
        try:
            keys = self.headers.get_all("X-Api-Key") or []
            require(len(keys) == 1 and hmac.compare_digest(keys[0], self.server.key))
            require(not self.headers.get("Transfer-Encoding"))
            size = int(self.headers["Content-Length"])
            require(0 < size <= 1024 and len(self.headers.get_all("Content-Length")) == 1)
            body = json.loads(self.rfile.read(size))
            require(type(body) is dict)
            result = self.dispatch(body)
            status = 200
        except Exception:  # noqa: BLE001 - Fail closed without exposing local paths or provider details.
            status, result = 409, {"error": "operation blocked or unresolved"}
        data = json.dumps(result).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def enroll(rows, backup, library, exchange):
    require(type(rows) is list)
    entries = {}
    seen = set()
    for row in rows:
        require(type(row) is dict and "id" in row)
        key = positive(row["id"])
        require(key not in seen)
        seen.add(key)
        # Both finished and uncertain claims survive process restart. Never
        # reconstruct a dispatch from an old manifest or reopen this slot.
        if any(os.path.lexists(exchange / f"{key}.{suffix}") for suffix in ("claimed", "completed")):
            continue
        entries[key] = Entry(row, backup, library, exchange)
    return entries


def main():
    require(sys.platform == "linux" and os.geteuid() != 0)
    os.umask(0o077)
    key = Path("/run/secrets/recovery").read_text().strip()
    require(len(key) >= 32)
    backup, library, exchange = Path("/snapshot"), Path("/library"), Path("/library/.media-recovery")
    readonly(backup)
    require(exchange.is_dir() and not exchange.is_symlink() and exchange.stat().st_mode & 0o077 == 0)
    manifest = Path("/etc/media-recovery/entries.json")
    require(manifest.stat().st_size <= 1048576)
    entries = enroll(json.loads(manifest.read_bytes()), backup, library, exchange)
    with HTTPServer(("127.0.0.1", 8097), Handler) as server:
        server.key, server.entries = key, entries
        server.serve_forever()


if __name__ == "__main__":
    main()
