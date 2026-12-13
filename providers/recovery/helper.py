"""Loopback-only Linux sidecar for operator-enrolled recovery entries.

Run under a dedicated unprivileged account. The backup snapshot and enrollment
manifest must be immutable for the lifetime of the process. The library and
exchange directories are exclusively writable by this helper during cutover.
"""
import ctypes
import fcntl
import hashlib
import hmac
import http.client
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import stat
import sys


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


def stamp(path):
    info = path.lstat()
    return [info.st_dev, info.st_ino, info.st_size, info.st_ctime_ns, info.st_mtime_ns]


def verified_file(path, expected, size):
    require(stat.S_ISREG(path.lstat().st_mode) and size > 0)
    before = stamp(path)
    require(before[2] == size and path.stat().st_blocks * 512 >= size)
    with path.open("rb") as stream:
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


def provider(kind, method, resource):
    app, port = ("radarr", 7878) if kind == "movie" else ("sonarr", 8989)
    key = Path("/run/secrets/" + app).read_text().strip()
    require(key)
    conn = http.client.HTTPConnection(app, port, timeout=2)
    try:
        conn.request("GET" if method == "ABSENT" else method, "/api/v3/" + resource, headers={"X-Api-Key": key})
        response = conn.getresponse()
        if method == "ABSENT":
            require(response.status == 404)
            return True
        require(response.status in ((200, 202, 204) if method == "DELETE" else (200,)))
        if method == "GET":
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
        self.entry = manifest
        self.key = positive(manifest["id"])
        self.kind = manifest["media_type"]
        require(self.kind in ("movie", "episode"))
        self.item = positive(manifest["arr_id"])
        self.file_id = positive(manifest["file_id"])
        relative = manifest["relative_path"]
        require(not relative.startswith(".") and manifest["arr_path"] == "/media/" + relative)
        self.live = child(library, relative)
        require(self.live.suffix.lower() in (".mkv", ".mp4") and self.live.is_symlink())
        require(self.live.parent.stat().st_dev == exchange.stat().st_dev)
        self.initial = stamp(self.live)
        require(self.live.lstat().st_nlink == 1)
        require(self.live.parent.resolve() == self.live.parent)
        self.original = child(backup, str(self.key) + "/original")
        self.metadata = child(backup, str(self.key) + "/metadata.json")
        self.original_id = verified_file(self.original, manifest["sha256"], manifest["size"])
        self.metadata_id = verified_file(self.metadata, manifest["metadata_sha256"],
                                         manifest["metadata_size"])
        require(self.metadata_id[2] <= 2097152)
        doc = json.loads(self.metadata.read_bytes())
        require(doc["item"]["title"] and doc["item"]["path"] if self.kind == "movie" else doc["item"]["title"])
        require(doc["item"]["id"] == self.item and doc["file"]["id"] == self.file_id)
        require(doc["file"]["size"] == manifest["size"] and doc["file"]["path"] == manifest["arr_path"])
        require(doc["link"] == manifest["link"] and doc["sha256"] == manifest["sha256"])
        self.doc = doc
        self.release = None
        if "release_id" in manifest:
            self.release = positive(manifest["release_id"])
            self.incoming = exchange / f"{self.key}-{self.release}.ready"
            require(self.incoming.stat().st_nlink == 1)
            self.incoming_id = verified_file(self.incoming, manifest["release_sha256"],
                                             manifest["release_size"])
        self.receipt = exchange / f"{self.key}.claimed"
        self.quarantine = exchange / f"{self.key}.removed"

    def check_arr(self):
        item = provider(self.kind, "GET", f"{self.kind}/{self.item}")
        file = provider(self.kind, "GET", f"{self.kind}file/{self.file_id}")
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
            episodes = provider("episode", "GET", f"episode?episodeFileId={self.file_id}")
            require(len(episodes) == 1 and episodes[0]["id"] == self.item)
        return digest([item, file])

    def preview(self, action, body):
        require(not os.path.lexists(self.receipt) and not os.path.lexists(self.quarantine))
        require(positive(body["id"]) == self.key)
        if action == "delete":
            require(set(body) == {"id", "remove_record"} and type(body["remove_record"]) is bool)
            require(not body["remove_record"] or self.kind == "movie")
        else:
            require(action == "replace" and set(body) == {"id", "release_id"})
            require(positive(body["release_id"]) == self.release)
            require(stamp(self.incoming) == self.incoming_id)
        require(self.live.parent.resolve() == self.live.parent)
        arr = self.check_arr()
        readonly(self.backup)
        require(stamp(self.original) == self.original_id and stamp(self.metadata) == self.metadata_id)
        require(stamp(self.live) == self.initial and os.readlink(self.live) == self.entry["link"])
        revision = digest([action, body, self.entry, self.initial, self.original_id, self.metadata_id,
                           getattr(self, "incoming_id", None), arr])
        return dict(id=self.key, arr_id=self.item, media_type=self.kind, file_id=self.file_id,
                    size=self.entry["size"], offline_verified=True, metadata_verified=True,
                    remove_record=body.get("remove_record", False), release_id=body.get("release_id"),
                    revision=revision)

    def perform(self, action, body, execute):
        fields = dict(body)
        expected = fields.pop("revision") if execute else None
        report = self.preview(action, fields)
        if not execute:
            return report
        require(report["revision"] == expected)
        # Preserve the claim after every failure. An operator must reconcile it.
        with self.receipt.open("x") as stream:
            stream.write(expected)
            stream.flush()
            os.fsync(stream.fileno())
        sync_dir(self.exchange)
        require(stamp(self.live) == self.initial)
        if action == "replace":
            require(stamp(self.incoming) == self.incoming_id)
            rename(self.incoming, self.live, exchange=True)
            require(stamp(self.live)[:3] == self.incoming_id[:3])
        else:
            rename(self.live, self.quarantine)
            require(stamp(self.quarantine)[:3] == self.initial[:3])
            if report["remove_record"]:
                # Never ask Arr to recurse into the library or add exclusions.
                provider("movie", "DELETE", f"movie/{self.item}?deleteFiles=false&addImportExclusion=false")
                require(provider("movie", "ABSENT", f"movie/{self.item}") is True)
        with self.receipt.open("a") as stream:
            stream.write("\ncompleted")
            stream.flush()
            os.fsync(stream.fileno())
        return dict(report, status="completed")


class Handler(BaseHTTPRequestHandler):
    def setup(self):
        super().setup()
        self.connection.settimeout(4)

    def log_message(self, *_):
        pass

    def do_POST(self):
        try:
            keys = self.headers.get_all("X-Api-Key") or []
            require(len(keys) == 1 and hmac.compare_digest(keys[0], self.server.key))
            require(not self.headers.get("Transfer-Encoding"))
            size = int(self.headers["Content-Length"])
            require(0 < size <= 1024 and len(self.headers.get_all("Content-Length")) == 1)
            body = json.loads(self.rfile.read(size))
            require(type(body) is dict)
            action, execute = {
                "/v1/delete/preview": ("delete", False), "/v1/delete": ("delete", True),
                "/v1/replace/preview": ("replace", False), "/v1/replace": ("replace", True),
            }[self.path]
            entry = self.server.entries[positive(body["id"])]
            with open("/run/locks/media-stack.lock", "rb") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                result = entry.perform(action, body, execute)
            status = 200
        except Exception:
            status, result = 409, {"error": "operation blocked or unresolved"}
        data = json.dumps(result).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def enroll(rows, backup, library, exchange):
    entries = {}
    seen = set()
    for row in rows:
        key = positive(row["id"])
        require(key not in seen)
        seen.add(key)
        # Both finished and uncertain claims survive process restart. Never
        # reconstruct a dispatch from an old manifest or reopen this slot.
        if os.path.lexists(exchange / f"{key}.claimed"):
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
