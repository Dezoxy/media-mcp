"""Optional Linux link-only helper. Only the unprivileged child serves HTTP."""
import fcntl
import json
import os
import socket
import signal
import stat
from contextlib import ExitStack
from multiprocessing.connection import Connection
from pathlib import Path

import helper
import writer_guard
from candidates import candidates
from helper import digest, positive, provider, require, sync_dir, virtual_target

LIBRARY = Path("/library")
STATE = Path("/state")
LOCK = Path("/run/locks/media-stack.lock")
LIMIT = 2097152


def identity(kind, item, file):
    require(kind in ("movie", "episode") and item["hasFile"] is True and item["title"])
    key = positive(item["id"])
    fid = positive(file["id"])
    require(type(file["size"]) is int and file["size"] > 0)
    if kind == "movie":
        require(positive(file["movieId"]) == key and positive(item["movieFile"]["id"]) == fid)
        positive(item["tmdbId"])
        require(Path(file["path"]).parent == Path(item["path"]))
        root = "movies"
    else:
        require(positive(item["episodeFileId"]) == fid)
        require(positive(item["seriesId"]) == positive(file["seriesId"]))
        require(all(type(item[k]) is int and item[k] >= 0 for k in ("seasonNumber", "episodeNumber")))
        root = "series"
    require(file["path"].startswith(f"/media/{root}/"))
    relative = file["path"][7:]
    require(len(writer_guard._parts(relative)) >= 2)
    return relative


def inspect_link(fd, name):
    def info():
        s = os.stat(name, dir_fd=fd, follow_symlinks=False)
        require(stat.S_ISLNK(s.st_mode) and s.st_nlink == 1)
        return [s.st_dev, s.st_ino, s.st_ctime_ns, s.st_uid, s.st_gid]

    stamp = info()
    target = virtual_target(os.readlink(name, dir_fd=fd), Path(name).suffix.lower())
    require(info() == stamp)
    return target, stamp


def prepare(action, body):
    kind, key = body["media_type"], positive(body["id"])
    require(kind in ("movie", "episode") and action in ("delete", "replace", "candidates"))
    require(set(body) == ({"media_type", "id", "release_id"} if action == "replace" else {"media_type", "id"}))
    item = provider(kind, f"{kind}/{key}")
    require(positive(item["id"]) == key)
    fid = positive(item["movieFile"]["id"] if kind == "movie" else item["episodeFileId"])
    file = provider(kind, f"{kind}file/{fid}")
    relative = identity(kind, item, file)
    if kind == "episode":
        episodes = provider(kind, f"episode?episodeFileId={fid}")
        require(len(episodes) == 1 and positive(episodes[0]["id"]) == key)
    with ExitStack() as stack:
        fd = writer_guard._directory(stack, LIBRARY)
        for part in writer_guard._parts(relative):
            fd = writer_guard._directory(stack, part, fd)
        link, stamp = inspect_link(fd, Path(relative).name)
    incoming = None
    if action != "delete":
        options = candidates(kind, item, file, link)
        if action == "candidates":
            return {"candidates": [{"release_id": o["release_id"], "label": o["label"]} for o in options],
                    "availability_verified": False}
        release = positive(body["release_id"])
        incoming, = [o["link"] for o in options if o["release_id"] == release]
        require(virtual_target(incoming, Path(relative).suffix.lower()) != link)
    return dict(action=action, request=body, item=item, file=file, link=link, stamp=stamp, incoming=incoming)


def save(path, data):
    with path.open("xb") as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())
    sync_dir(STATE)


def change(doc, expected):
    require(digest(doc) == expected)
    kind = doc["request"]["media_type"]
    relative = identity(kind, doc["item"], doc["file"])
    name = Path(relative).name
    incoming = doc["incoming"]
    require(doc["request"]["id"] == doc["item"]["id"])
    if doc["action"] == "replace":
        positive(doc["request"]["release_id"])
        require(virtual_target(incoming, Path(name).suffix.lower()) != doc["link"])
    else:
        require(doc["action"] == "delete" and incoming is None)
    with writer_guard.protect(LIBRARY, relative, STATE) as fd:
        require(inspect_link(fd, name) == (doc["link"], doc["stamp"]))
        # An unresolved mutation blocks all further changes until reconciled.
        save(STATE / "pending", expected.encode())
        save(STATE / (expected + ".json"), json.dumps(doc).encode())
        if incoming:
            temp = ".replacement-" + expected
            os.symlink(incoming, temp, dir_fd=fd)
            os.chown(temp, *doc["stamp"][3:], dir_fd=fd, follow_symlinks=False)
            os.replace(temp, name, src_dir_fd=fd, dst_dir_fd=fd)
            require(inspect_link(fd, name)[0] == incoming)
        else:
            os.unlink(name, dir_fd=fd)
        os.fsync(fd)
    save(STATE / (expected + ".completed"), expected.encode())
    (STATE / "pending").unlink()
    sync_dir(STATE)


def locked(wait=False):
    lock = LOCK.open("rb")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | (0 if wait else fcntl.LOCK_NB))
        return lock
    except Exception:
        lock.close()
        raise


ROUTES = {
    "/v3/candidates": ("candidates", False),
    "/v3/delete/preview": ("delete", False), "/v3/delete": ("delete", True),
    "/v3/replace/preview": ("replace", False), "/v3/replace": ("replace", True),
}


def drop_privileges():
    os.setgroups([])
    os.setgid(65530)
    os.setuid(65530)


def resolve(action, body, listener):
    # The listener cannot supply a path or a metadata document to the writer.
    reader, writer = socket.socketpair()
    pid = os.fork()
    if not pid:
        try:
            listener.close()
            reader.close()
            drop_privileges()
            signal.alarm(9)
            with Connection(writer.detach()) as channel:
                data = json.dumps(prepare(action, body)).encode()
                require(len(data) <= LIMIT)
                channel.send_bytes(data)
        except BaseException:
            os._exit(1)
        os._exit(0)
    writer.close()
    try:
        with Connection(reader.detach()) as channel:
            data = channel.recv_bytes(LIMIT)
    finally:
        _, status = os.waitpid(pid, 0)
    require(status == 0)
    return json.loads(data)


def process(route, body, listener):
    action, execute = ROUTES[route]
    expected = body.pop("revision") if execute else None
    doc = resolve(action, body, listener)
    if action == "candidates":
        return doc
    revision = digest(doc)
    report = dict(id=body["id"], arr_id=body["id"], media_type=body["media_type"],
                  file_id=doc["file"]["id"], size=doc["file"]["size"], link_verified=True,
                  metadata_verified=True, replacement_link_verified=action == "replace",
                  remove_record=False, release_id=body.get("release_id"), revision=revision)
    if execute:
        require(expected == revision)
        with locked():
            change(doc, expected)
        report["status"] = "completed"
    return report


class Handler(helper.Handler):
    def dispatch(self, body):
        require(self.path in ROUTES)
        request = json.dumps([self.path, body]).encode()
        require(len(request) <= 4096)
        self.server.channel.send_bytes(request)
        result = json.loads(self.server.channel.recv_bytes(8192))
        require(isinstance(result, dict))
        return result


def main():
    os.umask(0o077)
    with locked(wait=True):
        writer_guard.recover(LIBRARY, STATE)
    parent, child = socket.socketpair()
    if not os.fork():
        parent.close()
        drop_privileges()
        key = Path("/run/secrets/recovery").read_text().strip()
        require(len(key) >= 32)
        with helper.HTTPServer(("127.0.0.1", 8097), Handler) as server:
            server.key, server.channel = key, Connection(child.detach())
            server.serve_forever()
        return
    child.close()
    with Connection(parent.detach()) as channel:
        while True:
            raw = channel.recv_bytes(4096)
            route = None
            try:
                route, body = json.loads(raw)
                result = process(route, body, channel)
            except Exception:
                result = None
                if route in ("/v3/delete", "/v3/replace"):
                    print("media_recovery result=unresolved", flush=True)
            else:
                if result.get("status") == "completed":
                    print("media_recovery result=completed", flush=True)
            channel.send_bytes(json.dumps(result).encode())


if __name__ == "__main__":
    main()
