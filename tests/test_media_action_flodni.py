"""Verify exact Flodni probes and tracker scrapes against local fixtures."""

from datetime import datetime, timedelta, timezone
import json
import time

from action_support import ACTION_TOKEN
from actions_engine import ActionServer, ProviderResponse

PROBE_MOVIE = "flodni_probe_movie"
PROBE_EPISODE = "flodni_probe_episode"
SCRAPE_MOVIE = "flodni_scrape_movie"
SCRAPE_EPISODE = "flodni_scrape_episode"
MOVIE_ARGS = {"target_id": 12}
EPISODE_ARGS = {"target_id": 13}
LIST = "/api/library/list"
FILE = "/api/library/file"
PROBE = "/api/library/probe"
SCRAPE = "/api/torrents/scrape"
STATUS = SCRAPE + "/status"
HEALTH = "/api/torrents/health"
FLODNI_KEY = "synthetic-flodni-action-key_20"
MOVIE_HASH = "0123456789abcdef0123456789abcdef01234567"
EPISODE_HASH = "abcdef0123456789abcdef0123456789abcdef01"
OLD_HASH = "1111111122222222333333334444444455555555"
PRIVATE = "synthetic-Flodni-private-upstream_20"
PRIVATE_ROOT = "/synthetic-private-flodni-fixture"
MOVIE_FILE = "Synthetic.Private.Movie.2021.mkv"
EPISODE_FILE = "Synthetic.Private.Series.S02E03.mkv"


class ArrImport:
    def __init__(self, server, name, entity, target, file_id, info_hash, basename):
        self.name = name
        self.key = f"synthetic-{name}-action-key_20"
        self.item_path = f"/api/v3/{entity}/{target}"
        self.target = target
        self.item = {"id": target, "hasFile": True, f"{entity}FileId": file_id, "title": PRIVATE}
        if entity == "movie":
            self.item.update(tmdbId=512, movieFile={"id": file_id})
        else:
            self.item.update(seriesId=18, seasonNumber=2, episodeNumber=3)
        parameter = "movieIds" if entity == "movie" else "episodeId"
        self.history_query = {
            "page": ["1"], "pageSize": ["10"], "sortKey": ["date"],
            "sortDirection": ["descending"], "eventType": ["3"], parameter: [str(target)],
        }
        self.current = {
            f"{entity}Id": target, "eventType": "downloadFolderImported",
            "downloadId": info_hash.upper(), "date": "2026-01-02T03:04:05Z",
            "data": {"fileId": str(file_id), "droppedPath": f"{PRIVATE_ROOT}/staging/{basename}"},
            "sourceTitle": PRIVATE,
        }
        self.history = [
            {**self.current, "date": "2026-01-04T03:04:05Z", "downloadId": OLD_HASH,
             "data": {**self.current["data"], "fileId": str(file_id + 1)}},
            self.current,
        ]
        fixture = server.mock_provider(self.respond)
        self.requests = fixture.requests
        self.settings = {
            "url": fixture.url, "api_key_file": server.secret_file(f"{name}.key", self.key),
        }

    def respond(self, request):
        if request.headers.get("x-api-key") != self.key or request.method != "GET":
            return ProviderResponse(401, {})
        if request.path == self.item_path and request.query == {}:
            return ProviderResponse(200, self.item)
        if request.path == "/api/v3/history" and request.query == self.history_query:
            return ProviderResponse(200, {
                "page": 1, "pageSize": 10, "totalRecords": len(self.history),
                "records": self.history,
            })
        return ProviderResponse(404, {"message": PRIVATE})


def stub(info_hash, group, basename, index, **identity):
    return {
        "hash": info_hash, "path": f"{PRIVATE_ROOT}/{group}/{basename}",
        "fuse_path": f"{group}/{basename}", "file_index": index,
        "size": 1_234_567, "linked": True, **identity,
    }


class MediaActionFlodni(ActionServer):
    def setUp(self):
        super().setUp()
        self.movie = ArrImport(self, "radarr", "movie", 12, 21, MOVIE_HASH, MOVIE_FILE)
        self.episode = ArrImport(self, "sonarr", "episode", 13, 22, EPISODE_HASH, EPISODE_FILE)
        self.movie_stub = stub(MOVIE_HASH, "movies", MOVIE_FILE, 1)
        self.episode_stub = stub(EPISODE_HASH, "tv", EPISODE_FILE, 3, season=2, episode=3)
        self.stubs = {
            "movies": [stub(OLD_HASH, "movies", f"old/older-{MOVIE_FILE}", 2), self.movie_stub],
            "tv": [self.episode_stub],
        }
        self.file_override = {}
        self.probe_override = None
        self.scrape_override = None
        self.scrape_status = ProviderResponse(200, {"state": "none", "previous": None})
        self.health_rows = []
        self.run_id = 80
        self.started_at = self.utc_now()
        self.flodni = self.mock_provider(self.respond)
        self.ready_file = self.home / "ready.json"
        self.ready_file.write_text(json.dumps({
            "observed_at": int(time.time()), "playback_idle": True,
            "storage_healthy": True, "maintenance_clear": True,
        }), encoding="utf-8")
        self.ready_file.chmod(0o600)
        self.start('readiness_file = "ready.json"\n' + self.config(
            [PROBE_MOVIE, PROBE_EPISODE, SCRAPE_MOVIE, SCRAPE_EPISODE],
            radarr=self.movie.settings, sonarr=self.episode.settings,
            flodni={"url": self.flodni.url, "api_key_file": self.secret_file("flodni.key", FLODNI_KEY)},
        ))

    @staticmethod
    def utc_now():
        return datetime.now(timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z")

    def scrape_pass(self, state="done", **changes):
        return {
            "run_id": self.run_id, "trigger": "manual", "scope": "one",
            "state": state, "started_at": self.started_at,
            "finished_at": self.started_at if state == "done" else None,
            "torrents": 1, "ok": int(state == "done"), "errors": 0, "skipped": 0,
            **changes,
        }

    def health_row(self, info_hash, **changes):
        return {
            "hash": info_hash, "consecutive_failures": 0, "files": [], "swarm": None,
            "scrape": {
                "run_id": self.run_id, "scraped_at": self.started_at, "error": None,
                "source": "http", "seeders": 2, "leechers": 1, "answered": 1,
                "failed": 0, "unscrapable": 0, "unknown": 0, **changes,
            },
        }

    def respond(self, request):
        if request.headers.get("authorization") != f"Bearer {FLODNI_KEY}":
            return ProviderResponse(401, {"message": PRIVATE})
        if request.method == "GET":
            if request.path == LIST:
                for group, stubs in self.stubs.items():
                    if request.query == {"type": [group]}:
                        return ProviderResponse(200, stubs)
            if request.path == FILE:
                for group, stubs in self.stubs.items():
                    for item in stubs:
                        if request.query == {
                            "hash": [item["hash"]], "file_index": [str(item["file_index"])],
                        }:
                            keys = ("path", "fuse_path", "size", "season", "episode")
                            details = {key: item[key] for key in keys if key in item}
                            details["type"] = "movie" if group == "movies" else "tv"
                            return ProviderResponse(200, {
                                "hash": item["hash"], "file_index": item["file_index"],
                                "stub": details, **self.file_override,
                            })
            if request.path == STATUS and request.query == {}:
                return self.scrape_status
            if request.path == HEALTH and request.query == {}:
                return ProviderResponse(200, {
                    "total": len(self.health_rows), "torrents": self.health_rows, "scrape_pass": None,
                })
        if request.method == "POST":
            if request.path == PROBE and request.query == {}:
                return self.probe_override or ProviderResponse(200, {
                    "hash": request.json()["hash"], "outcome": "served", "reason": "verified",
                })
            if request.path == SCRAPE and request.query in (
                {"hash": [MOVIE_HASH]}, {"hash": [EPISODE_HASH]},
            ) and request.body == b"":
                if self.scrape_override is not None:
                    return self.scrape_override
                self.run_id += 1
                self.started_at = self.utc_now()
                return ProviderResponse(202, {"run_id": self.run_id, "started_at": self.started_at})
        return ProviderResponse(404, {"message": PRIVATE})

    def assert_redacted(self, wire):
        for marker in (PRIVATE, PRIVATE_ROOT, MOVIE_FILE, EPISODE_FILE, ACTION_TOKEN,
                       FLODNI_KEY, self.movie.key, self.episode.key, self.flodni.url,
                       self.movie.settings["url"], self.episode.settings["url"], str(self.home),
                       MOVIE_HASH, EPISODE_HASH, OLD_HASH):
            self.assertNotIn(marker.lower(), wire.lower())

    def report(self, name, arguments, *, denied=False):
        result = self.call(name, arguments)
        self.assert_redacted(json.dumps(result))
        self.assertEqual(bool(result.get("isError")), denied, result)
        return result["structuredContent"]

    def approve(self, name, arguments):
        preview = self.report(name, arguments)
        self.assertEqual(preview["state"], "pending")
        code, terminal = self.local("approve", preview["plan_id"])
        self.assertEqual(code, 0, terminal)
        self.assertIn(name, terminal)
        self.assert_redacted(terminal)
        return {"plan_id": preview["plan_id"]}

    def assert_posts(self, *expected):
        posts = [r for r in self.flodni.requests if r.method != "GET"]
        self.assertEqual([(r.method, r.path, r.query, r.json() if r.body else None) for r in posts],
                         [("POST", path, query, payload) for path, query, payload in expected])
        for request in self.flodni.requests:
            self.assertEqual(request.headers.get("authorization"), f"Bearer {FLODNI_KEY}")
            self.assertNotIn("x-api-key", request.headers)
        for arr in (self.movie, self.episode):
            for request in arr.requests:
                self.assertEqual(request.method, "GET")
                self.assertEqual(request.headers.get("x-api-key"), arr.key)
                self.assertNotIn("authorization", request.headers)

    def test_exact_probes_use_current_file_history_and_never_repeat(self):
        for name, args in ((PROBE_MOVIE, MOVIE_ARGS), (PROBE_EPISODE, EPISODE_ARGS)):
            with self.subTest(operation=name):
                start = len(self.flodni.requests)
                preview = self.approve(name, args)
                self.assertEqual([r.path for r in self.flodni.requests[start:]], [LIST, FILE])
                observed = self.report("action_execute", preview)
                self.assertEqual((observed["state"], observed["result"]), ("verified", "probe_served"))
                self.assertEqual(self.report("action_verify", preview)["state"], "verified")
                self.report("action_execute", preview, denied=True)
                self.assertEqual([r.path for r in self.flodni.requests[start:]],
                                 [LIST, FILE, LIST, FILE, PROBE])
        self.assert_posts(
            (PROBE, {}, {"hash": MOVIE_HASH, "fuse_path": self.movie_stub["fuse_path"]}),
            (PROBE, {}, {"hash": EPISODE_HASH, "fuse_path": self.episode_stub["fuse_path"]}),
        )
        self.assert_redacted(self.journal.read_bytes().decode(errors="ignore"))

    def test_large_library_list_is_allowed_without_raising_the_file_response_limit(self):
        neighbors = [
            stub(f"{index:040x}", "movies", f"fixture-{index:05d}/Synthetic Item.mkv", 1)
            for index in range(1, 10_001)
        ]
        self.stubs["movies"] = [*neighbors, self.movie_stub]
        self.assertGreater(len(json.dumps(self.stubs["movies"]).encode()), 2 * 1024 * 1024)
        plan = self.approve(PROBE_MOVIE, MOVIE_ARGS)
        self.assertEqual(self.report("action_execute", plan)["state"], "verified")

        self.file_override = {"oversize": "x" * (2 * 1024 * 1024)}
        self.report(PROBE_MOVIE, MOVIE_ARGS, denied=True)
        self.assert_posts(
            (PROBE, {}, {"hash": MOVIE_HASH, "fuse_path": self.movie_stub["fuse_path"]}),
        )

    def test_ambiguous_evidence_or_client_overrides_cannot_submit(self):
        self.movie.history.append(self.movie.current.copy())
        self.report(PROBE_MOVIE, MOVIE_ARGS, denied=True)
        self.report(SCRAPE_MOVIE, MOVIE_ARGS, denied=True)
        self.movie.history.pop()
        self.stubs["movies"].append(stub(OLD_HASH, "movies", f"old/{MOVIE_FILE}", 2))
        self.report(PROBE_MOVIE, MOVIE_ARGS, denied=True)
        self.stubs["movies"].pop()
        self.stubs["movies"].append(self.movie_stub.copy())
        self.report(PROBE_MOVIE, MOVIE_ARGS, denied=True)
        self.stubs["movies"].pop()
        self.movie_stub["file_index"] = 0
        self.report(PROBE_MOVIE, MOVIE_ARGS, denied=True)
        self.report(SCRAPE_MOVIE, MOVIE_ARGS, denied=True)
        self.movie_stub["file_index"] = 1
        self.file_override = {"file_index": 5}
        self.report(PROBE_MOVIE, MOVIE_ARGS, denied=True)
        self.file_override = {}
        self.movie.item["movieFile"]["id"] = 99
        self.report(PROBE_MOVIE, MOVIE_ARGS, denied=True)
        self.scrape_status = ProviderResponse(200, self.scrape_pass("running", previous=None))
        self.report(SCRAPE_EPISODE, EPISODE_ARGS, denied=True)
        self.report(SCRAPE_EPISODE, {**EPISODE_ARGS, "hash": EPISODE_HASH}, denied=True)
        self.report(PROBE_EPISODE, {**EPISODE_ARGS, "fuse_path": PRIVATE_ROOT}, denied=True)
        self.assert_posts()

    def test_link_and_file_index_drift_invalidate_approved_scope(self):
        movie_plan = self.approve(PROBE_MOVIE, MOVIE_ARGS)
        episode_plan = self.approve(SCRAPE_EPISODE, EPISODE_ARGS)
        self.movie_stub["linked"] = False
        self.episode_stub["file_index"] = 4
        self.assertEqual(self.report("action_execute", movie_plan)["state"], "stale")
        self.assertEqual(self.report("action_execute", episode_plan)["state"], "stale")
        self.assert_posts()

    def test_probes_recheck_readiness_while_scrape_keeps_one_exact_hash(self):
        plan = self.approve(PROBE_MOVIE, MOVIE_ARGS)
        self.ready_file.unlink()
        self.assertEqual(self.report("action_execute", plan)["state"], "stale")
        self.report(PROBE_EPISODE, EPISODE_ARGS, denied=True)
        scrape = self.approve(SCRAPE_MOVIE, MOVIE_ARGS)
        submitted = self.report("action_execute", scrape)
        self.assertEqual(submitted["state"], "accepted")
        self.assertEqual(submitted["job_id"], self.run_id)
        self.assert_posts((SCRAPE, {"hash": [MOVIE_HASH]}, None))

    def test_busy_probe_and_scrape_are_failed_without_fallback(self):
        probe = self.approve(PROBE_MOVIE, MOVIE_ARGS)
        self.probe_override = ProviderResponse(429, {"message": PRIVATE})
        observed = self.report("action_execute", probe)
        self.assertEqual((observed["state"], observed["result"]), ("failed", "probe_busy"))
        self.report("action_execute", probe, denied=True)
        scrape = self.approve(SCRAPE_EPISODE, EPISODE_ARGS)
        self.scrape_override = ProviderResponse(409, {"run_id": 99, "message": PRIVATE})
        observed = self.report("action_execute", scrape)
        self.assertEqual((observed["state"], observed["result"]), ("failed", "scrape_busy"))
        self.assertIsNone(observed.get("job_id"))
        self.report("action_execute", scrape, denied=True)
        self.assert_posts(
            (PROBE, {}, {"hash": MOVIE_HASH, "fuse_path": self.movie_stub["fuse_path"]}),
            (SCRAPE, {"hash": [EPISODE_HASH]}, None),
        )

    def test_probe_reply_for_a_different_hash_is_unknown_and_cannot_replay(self):
        plan = self.approve(PROBE_EPISODE, EPISODE_ARGS)
        self.probe_override = ProviderResponse(200, {
            "hash": MOVIE_HASH, "outcome": "served", "reason": "verified",
        })
        self.assertEqual(self.report("action_execute", plan)["state"], "unknown")
        calls = len(self.flodni.requests)
        self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
        self.report("action_execute", plan, denied=True)
        self.assertEqual(len(self.flodni.requests), calls)
        self.assert_posts(
            (PROBE, {}, {"hash": EPISODE_HASH, "fuse_path": self.episode_stub["fuse_path"]}),
        )

    def test_scrape_poll_failure_and_stale_receipt_can_recover_from_previous_pass(self):
        plan = self.approve(SCRAPE_EPISODE, EPISODE_ARGS)
        submitted = self.report("action_execute", plan)
        self.assertEqual(submitted["state"], "accepted")
        self.assertEqual(submitted["job_id"], self.run_id)
        self.scrape_status = ProviderResponse(503, {"message": PRIVATE})
        self.report("action_verify", plan, denied=True)
        self.assertEqual(self.report("action_status", plan)["state"], "accepted")
        self.scrape_status = ProviderResponse(200, self.scrape_pass("running", previous=None))
        self.assertEqual(self.report("action_verify", plan)["state"], "running")
        self.scrape_status = ProviderResponse(200, self.scrape_pass(
            run_id=self.run_id + 1, previous=None,
        ))
        self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
        stale = datetime.fromisoformat(self.started_at) - timedelta(seconds=1)
        stale = stale.isoformat(timespec="seconds").replace("+00:00", "Z")
        self.scrape_status = ProviderResponse(200, self.scrape_pass(started_at=stale, previous=None))
        self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
        self.scrape_status = ProviderResponse(200, self.scrape_pass(
            "running", run_id=self.run_id + 1, trigger="schedule", scope="all", torrents=9,
            previous=self.scrape_pass(),
        ))
        self.health_rows = [self.health_row(MOVIE_HASH, run_id=self.run_id + 1),
                            self.health_row(EPISODE_HASH)]
        verified = self.report("action_verify", plan)
        self.assertEqual((verified["state"], verified["result"]), ("verified", "scrape_completed"))
        self.assertEqual(verified["job_id"], self.run_id)
        self.assert_posts((SCRAPE, {"hash": [EPISODE_HASH]}, None))
        self.assert_redacted(self.journal.read_bytes().decode(errors="ignore"))

    def test_scrape_rejects_nonmanual_broad_or_inconsistent_completed_passes(self):
        for change in ({"trigger": "schedule"}, {"scope": "all"}, {"ok": 2}):
            with self.subTest(change=change):
                self.scrape_status = ProviderResponse(200, {"state": "none", "previous": None})
                plan = self.approve(SCRAPE_MOVIE, MOVIE_ARGS)
                self.assertEqual(self.report("action_execute", plan)["state"], "accepted")
                self.scrape_status = ProviderResponse(200, self.scrape_pass(previous=None, **change))
                self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
                code, terminal = self.local("resolve", plan["plan_id"])
                self.assertEqual(code, 0, terminal)
                self.assert_redacted(terminal)
        self.assert_posts(*[(SCRAPE, {"hash": [MOVIE_HASH]}, None)] * 3)

    def test_completed_scrape_needs_unique_matching_health_receipt_in_pass_window(self):
        plan = self.approve(SCRAPE_MOVIE, MOVIE_ARGS)
        self.assertEqual(self.report("action_execute", plan)["state"], "accepted")
        self.scrape_status = ProviderResponse(200, self.scrape_pass(previous=None))
        started = datetime.fromisoformat(self.started_at)
        before = (started - timedelta(seconds=1)).isoformat(timespec="seconds").replace("+00:00", "Z")
        after = (started + timedelta(seconds=1)).isoformat(timespec="seconds").replace("+00:00", "Z")
        good = self.health_row(MOVIE_HASH)
        no_error_field = self.health_row(MOVIE_HASH)
        del no_error_field["scrape"]["error"]
        for case, rows in (
            ("wrong hash", [self.health_row(EPISODE_HASH)]),
            ("duplicate hash", [good, self.health_row(MOVIE_HASH)]),
            ("wrong run", [self.health_row(MOVIE_HASH, run_id=self.run_id + 1)]),
            ("outside start", [self.health_row(MOVIE_HASH, scraped_at=before)]),
            ("outside finish", [self.health_row(MOVIE_HASH, scraped_at=after)]),
            ("missing receipt", [{**good, "scrape": None}]),
            ("missing error field", [no_error_field]),
            ("positive count with error", [self.health_row(MOVIE_HASH, error=PRIVATE)]),
        ):
            with self.subTest(case=case):
                self.health_rows = rows
                self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
        self.health_rows = [self.health_row(EPISODE_HASH), good]
        verified = self.report("action_verify", plan)
        self.assertEqual((verified["state"], verified["result"]), ("verified", "scrape_completed"))
        self.assertTrue(any(r.path == HEALTH for r in self.flodni.requests))
        self.assert_posts((SCRAPE, {"hash": [MOVIE_HASH]}, None))

    def test_scrape_failure_needs_receipt_error_and_skip_remains_unknown(self):
        plan = self.approve(SCRAPE_MOVIE, MOVIE_ARGS)
        self.assertEqual(self.report("action_execute", plan)["state"], "accepted")
        self.scrape_status = ProviderResponse(200, self.scrape_pass(ok=0, errors=1, previous=None))
        for error in (None, ""):
            self.health_rows = [self.health_row(
                MOVIE_HASH, error=error, source=None, seeders=None, leechers=None,
                answered=0, failed=1,
            )]
            self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
        self.health_rows[0]["scrape"]["error"] = PRIVATE
        observed = self.report("action_verify", plan)
        self.assertEqual((observed["state"], observed["result"]), ("failed", "scrape_failed"))

        plan = self.approve(SCRAPE_EPISODE, EPISODE_ARGS)
        self.assertEqual(self.report("action_execute", plan)["state"], "accepted")
        self.scrape_status = ProviderResponse(200, self.scrape_pass(ok=0, skipped=1, previous=None))
        self.health_rows = []
        self.assertEqual(self.report("action_verify", plan)["state"], "unknown")
        self.report("action_execute", plan, denied=True)
        self.assert_posts((SCRAPE, {"hash": [MOVIE_HASH]}, None),
                          (SCRAPE, {"hash": [EPISODE_HASH]}, None))
