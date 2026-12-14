"""Find already-filed alternatives from Arr import and Flodni stub metadata."""
import http.client
import json
import re
from collections import Counter
from pathlib import Path, PurePosixPath
from urllib.parse import urlencode


ROOT = "/cloud/virtual/"
HISTORY_LIMIT = 25
MAX_CANDIDATES = 10
MAX_I32 = 2147483647
HASH = re.compile(r"[0-9a-f]{40}", re.ASCII | re.IGNORECASE)
VIDEO = {".mkv", ".mp4"}


def _get(host, port, resource, auth_header, limit):
    with (Path("/run/secrets") / host).open() as token_file:
        token = token_file.read(1025).strip()
    if not token or len(token) > 1024:
        raise ValueError("invalid credential")
    headers = {"Authorization": f"Bearer {token}"} if auth_header == "Authorization" else {
        auth_header: token,
    }
    conn = http.client.HTTPConnection(host, port, timeout=2)
    try:
        conn.request("GET", resource, headers=headers)
        response = conn.getresponse()
        if response.status != 200:
            raise ValueError("metadata unavailable")
        raw = response.read(limit + 1)
        if len(raw) > limit:
            raise ValueError("oversized metadata")
        return json.loads(raw)
    finally:
        conn.close()


def _arr_history(kind, item_id):
    host, port, filter_key = (
        ("radarr", 7878, "movieIds") if kind == "movie" else ("sonarr", 8989, "episodeId")
    )
    query = urlencode({
        "page": 1, "pageSize": HISTORY_LIMIT, "sortKey": "date", "sortDirection": "descending",
        "eventType": 3, filter_key: item_id,
    })
    return _get(host, port, "/api/v3/history?" + query, "X-Api-Key", 1024 * 1024)


def _flodni(resource, limit):
    return _get("flodni", 9080, "/api/library/" + resource, "Authorization", limit)


def _id(value):
    # Arr serializes data.fileId as a string.
    if isinstance(value, str) and re.fullmatch(r"[1-9][0-9]{0,9}", value):
        value = int(value)
    return value if type(value) is int and 0 < value <= MAX_I32 else None


def _hash(value):
    if isinstance(value, str) and HASH.fullmatch(value):
        return value.lower()
    return None


def _relative(value):
    return (
        isinstance(value, str) and 0 < len(value) <= 4096 and
        all(part not in ("", ".", "..") for part in value.split("/")) and
        all(ch.isprintable() and ch != "\\" for ch in value)
    )


def _basename(value):
    if not isinstance(value, str):
        return None
    if not _relative(value.removeprefix("/")):
        return None
    return value.rsplit("/", 1)[-1]


def _history(kind, item, wanted_file, basename):
    response = _arr_history(kind, item["id"])
    records = response["records"]
    if (
        response["page"] != 1 or response["pageSize"] != HISTORY_LIMIT or
        type(records) is not list or len(records) != response["totalRecords"] or
        len(records) > HISTORY_LIMIT
    ):
        return None, []
    imports = []
    for row in records:
        if row.get(f"{kind}Id") != item["id"] or row.get("eventType") != "downloadFolderImported":
            continue
        if kind == "episode" and row.get("seriesId") != item["seriesId"]:
            return None, []
        data = row.get("data") or {}
        imports.append((
            _id(row.get("id")), _id(data.get("fileId")), _hash(row.get("downloadId")),
            _basename(data.get("droppedPath")),
        ))

    current = [entry for entry in imports if entry[1] == wanted_file]
    if len(current) != 1 or not current[0][2] or current[0][3] != basename:
        return None, []
    original_hash = current[0][2]
    ids = Counter(entry[0] for entry in imports)
    file_ids = Counter(entry[1] for entry in imports)
    identities = Counter(entry[2:] for entry in imports)
    alternatives = [
        (release_id, info_hash, name)
        for release_id, file_id, info_hash, name in imports
        if release_id and file_id and file_id != wanted_file and info_hash and info_hash != original_hash
        and name and ids[release_id] == file_ids[file_id] == identities[(info_hash, name)] == 1
    ]
    return original_hash, alternatives


def _detail_matches(row, kind):
    query = urlencode({"hash": row["hash"], "file_index": row["file_index"]})
    answer = _flodni("file?" + query, 256 * 1024)
    stub = answer["stub"]
    return (
        _hash(answer["hash"]) == _hash(row["hash"])
        and type(answer["file_index"]) is int and answer["file_index"] == row["file_index"]
        and stub["type"] == kind and stub["fuse_path"] == row["fuse_path"]
        and stub["path"] == row["path"] and type(stub["size"]) is int and stub["size"] == row["size"]
        and (kind == "movie" or (
            stub.get("season", 0) == row.get("season", 0) and stub.get("episode") == row.get("episode")
        ))
    )


def _discover(kind, item, file, link):
    item_id, file_id = _id(item.get("id")), _id(file.get("id"))
    if kind not in ("movie", "episode") or not item_id or not file_id or item.get("hasFile") is not True:
        return []
    if kind == "movie":
        if file.get("movieId") != item_id or (item.get("movieFile") or {}).get("id") != file_id:
            return []
    elif (
        item.get("episodeFileId") != file_id or not _id(item.get("seriesId")) or
        type(item.get("seasonNumber")) is not int or item["seasonNumber"] < 0 or
        not _id(item.get("episodeNumber"))
    ):
        return []
    if not isinstance(link, str) or not link.startswith(ROOT) or not _relative(link[len(ROOT):]):
        return []
    suffix = PurePosixPath(link).suffix.lower()
    if suffix not in VIDEO or PurePosixPath(file["path"]).suffix.lower() != suffix:
        return []

    original_hash, alternatives = _history(kind, item, file_id, _basename(link))
    if not alternatives:
        return []
    media_kind = "movie" if kind == "movie" else "tv"
    stubs = _flodni(f"list?type={'movies' if kind == 'movie' else 'tv'}", 8 * 1024 * 1024)
    if type(stubs) is not list or not all(isinstance(row, dict) for row in stubs):
        return []
    paths = Counter(row.get("fuse_path") for row in stubs)
    indexes = Counter((_hash(row.get("hash")), row.get("file_index")) for row in stubs)
    original_path = link[len(ROOT):]
    for row in stubs:
        if row.get("fuse_path") == original_path and (
            paths[original_path] != 1 or _hash(row.get("hash")) != original_hash or
            row.get("size") != file.get("size")
        ):
            return []

    corroborated = []
    for release_id, info_hash, name in alternatives:
        matches = [
            row for row in stubs
            if _hash(row.get("hash")) == info_hash and _basename(row.get("fuse_path")) == name
        ]
        if len(matches) != 1:
            continue
        row = matches[0]
        path, index, size = row.get("fuse_path"), row.get("file_index"), row.get("size")
        if (
            not _relative(path) or path == original_path or PurePosixPath(path).suffix.lower() != suffix
            or paths[path] != 1 or type(index) is not int or not 0 <= index <= MAX_I32
            or indexes[(info_hash, index)] != 1 or type(size) is not int or size <= 0
            or not isinstance(row.get("path"), str) or not row["path"]
        ):
            continue
        if kind == "episode" and (
            row.get("season", 0) != item["seasonNumber"] or row.get("episode") != item["episodeNumber"]
        ):
            continue
        if kind == "movie" and item.get("imdbId") and row.get("imdb") and item["imdbId"] != row["imdb"]:
            continue
        if _detail_matches(row, media_kind):
            corroborated.append({
                "release_id": release_id,
                "label": f"Arr import {release_id}",
                "link": ROOT + path,
            })
        if len(corroborated) == MAX_CANDIDATES:
            break
    return corroborated


def candidates(kind: str, item: dict, file: dict, link: str) -> list[dict]:
    """Return bounded alternatives, re-reading the same metadata on each invocation."""
    try:
        return _discover(kind, item, file, link)
    except (OSError, http.client.HTTPException, ValueError, TypeError, KeyError, AttributeError, RecursionError):
        return []
