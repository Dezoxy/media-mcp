"""Exercise guarded Flodni writes and native Bazarr translations."""

import json
import time

from action_support import ACTION_TOKEN
from actions_engine import ActionServer, ProviderResponse
from test_media_action_flodni import (
    ArrImport, FILE, FLODNI_KEY, LIST, MOVIE_FILE, MOVIE_HASH, PRIVATE, PRIVATE_ROOT, stub,
)

WARM = "flodni_retry_warmup"
EVICT = "flodni_evict_cache_item"
REPAIR = "flodni_repair_library_item"
TRANSLATE = "lingarr_start_translation"
RETRY = "lingarr_retry_translation"
OPERATIONS = [WARM, EVICT, REPAIR, TRANSLATE, RETRY]
FILE_OPS = {WARM: "retry-warmup", EVICT: "evict-cache", REPAIR: "repair"}
FILE_STATES = {"retry-warmup": "queued", "evict-cache": "evicted", "repair": "repaired"}
MOVIE = {"target_id": 12, "media_type": "movie"}
EPISODE = {"target_id": 19, "media_type": "episode"}
FLODNI = "/api/library/file-action"
BAZARR_KEY = "synthetic-guarded-bazarr-key"
VIDEO_PATH = f"{PRIVATE_ROOT}/Test.mkv"
SOURCE_PATH = f"{PRIVATE_ROOT}/Test.en.srt"
TARGET_PATH = f"{PRIVATE_ROOT}/Test.hu.srt"
PREVIEW_ID = "c" * 64
CONFIRM = "action_confirm_execute"


class MediaActionGuarded(ActionServer):
    def setUp(self):
        super().setUp()
        self.movie = ArrImport(self, "radarr", "movie", 12, 21, MOVIE_HASH, MOVIE_FILE)
        self.sonarr = ArrImport(self, "sonarr", "episode", 19, 22, MOVIE_HASH, MOVIE_FILE)
        self.file = stub(MOVIE_HASH, "movies", MOVIE_FILE, 1)
        self.file_preview_id = PREVIEW_ID
        self.subtitles = [{
            "id": 7, "code2": "en", "path": SOURCE_PATH, "forced": False, "hi": False, "file_size": 100,
        }]
        self.eligible = True
        self.flodni_override = None
        self.bazarr_override = None
        self.flodni = self.mock_provider(self.respond_flodni)
        self.bazarr = self.mock_provider(self.respond_bazarr)
        (self.home / "ready.json").write_text(json.dumps({
            "observed_at": int(time.time()), "playback_idle": True,
            "storage_healthy": True, "maintenance_clear": True,
        }), encoding="utf-8")
        (self.home / "ready.json").chmod(0o600)
        self.start(
            'approval = "chatgpt"\nreadiness_file = "ready.json"\n'
            f"execute_l3 = {json.dumps(OPERATIONS)}\n"
            + self.config(
                OPERATIONS, radarr=self.movie.settings, sonarr=self.sonarr.settings,
                flodni={"url": self.flodni.url, "api_key_file": self.secret_file("flodni.key", FLODNI_KEY)},
                bazarr={"url": self.bazarr.url, "api_key_file": self.secret_file("bazarr.key", BAZARR_KEY)},
            )
        )

    def respond_flodni(self, req):
        if req.headers.get("authorization") != f"Bearer {FLODNI_KEY}":
            return ProviderResponse(401, {})
        if req.method == "GET" and req.path == LIST and req.query == {"type": ["movies"]}:
            return ProviderResponse(200, [self.file])
        if req.method == "GET" and req.path == FILE and req.query == {
            "hash": [MOVIE_HASH], "file_index": [str(self.file["file_index"])],
        }:
            return ProviderResponse(200, {
                "hash": MOVIE_HASH, "file_index": self.file["file_index"],
                "stub": {**self.file, "type": "movie"},
            })
        if req.method != "POST" or req.query:
            return ProviderResponse(404, {"message": PRIVATE})
        data = req.json()
        expected = {
            "hash": MOVIE_HASH, "file_index": self.file["file_index"], "path": self.file["fuse_path"],
        }
        if req.path == f"{FLODNI}/preview":
            action = data.get("action")
            if action in FILE_STATES and data == {**expected, "action": action}:
                return ProviderResponse(200, {
                    **data, "size": self.file["size"], "preview_id": self.file_preview_id,
                    "eligible": self.eligible, "replacement_file_index": 2 if action == "repair" else None,
                })
        for action, status in FILE_STATES.items():
            if req.path == f"{FLODNI}/{action}" and data == {
                **expected, "preview_id": self.file_preview_id,
            }:
                return self.flodni_override or ProviderResponse(200, {
                    **data, "action": action, "status": status,
                    "replacement_file_index": 2 if action == "repair" else None,
                })
        return ProviderResponse(404, {"message": PRIVATE})

    def respond_bazarr(self, req):
        if req.headers.get("x-api-key") != BAZARR_KEY:
            return ProviderResponse(401, {})
        for args, key in ((EPISODE, "sonarrEpisodeId"), (MOVIE, "radarrId")):
            method, path, query, _ = self.media_read(args)
            if (req.method, req.path, req.query) == (method, path, query):
                return ProviderResponse(200, {
                    "data": [{key: args["target_id"], "path": VIDEO_PATH, "subtitles": self.subtitles}],
                })
        if req.method == "PATCH" and req.path == "/api/subtitles" and not req.query:
            if req.json() in (self.translation_body(EPISODE), self.translation_body(MOVIE)):
                return self.bazarr_override or ProviderResponse(204, None)
        return ProviderResponse(404, {"message": PRIVATE})

    def translation_body(self, args):
        return {
            "action": "translate", "language": "hu", "path": SOURCE_PATH, "type": args["media_type"],
            "id": args["target_id"], "forced": "False", "hi": "False", "original_format": "False",
        }

    def assert_bazarr_requests(self, expected):
        self.assertEqual(
            [(r.method, r.path, r.query, r.json() if r.body else None) for r in self.bazarr.requests],
            expected,
        )
        self.assert_private_journal()

    def assert_private(self, wire):
        for marker in (
            ACTION_TOKEN, FLODNI_KEY, BAZARR_KEY, self.movie.key, PRIVATE,
            PRIVATE_ROOT, MOVIE_FILE, MOVIE_HASH, PREVIEW_ID,
            self.flodni.url, self.bazarr.url,
        ):
            self.assertNotIn(marker, wire)

    def report(self, name, args, *, denied=False):
        result = self.call(name, args)
        self.assert_private(json.dumps(result))
        self.assertEqual(bool(result.get("isError")), denied, result)
        return result["structuredContent"]

    def plan(self, action, args):
        pending = self.report(action, args)
        self.assertEqual(pending["state"], "pending")
        self.assertEqual(pending["risk"], "L3")
        self.assertEqual(pending["review"]["scope"], pending["scope"])
        return {"plan_id": pending["plan_id"], "review": pending["review"]}

    def assert_posts(self, provider, expected):
        self.assertEqual(
            [(r.path, r.json()) for r in provider.requests if r.method == "POST"],
            expected,
        )
        self.assert_private_journal()

    def assert_private_journal(self):
        for path in self.state.glob("actions.sqlite3*"):
            self.assert_private(path.read_bytes().decode(errors="ignore"))

    def file_body(self):
        return {"hash": MOVIE_HASH, "file_index": 1, "path": self.file["fuse_path"]}

    def test_exact_flodni_reviews_and_submissions(self):
        expected = []
        for operation, action in FILE_OPS.items():
            with self.subTest(operation=operation):
                plan = self.plan(operation, MOVIE)
                self.assertEqual(plan["review"]["scope"], {
                    "radarr_id": 12, "tmdb_id": 512, "file_id": 21, "file_index": 1,
                    "replacement_index": 2 if operation == REPAIR else 0,
                })
                expected += [(f"{FLODNI}/preview", {**self.file_body(), "action": action})]
                self.assert_posts(self.flodni, expected)
                changed = {**plan, "review": {**plan["review"], "target_id": 13}}
                self.report(CONFIRM, changed, denied=True)
                self.assert_posts(self.flodni, expected)
                state = "accepted" if operation == WARM else "verified"
                self.assertEqual(self.report(CONFIRM, plan)["state"], state)
                self.report(CONFIRM, plan, denied=True)
                expected += [
                    (f"{FLODNI}/preview", {**self.file_body(), "action": action}),
                    (f"{FLODNI}/{action}", {**self.file_body(), "preview_id": PREVIEW_ID}),
                ]
                self.assert_posts(self.flodni, expected)

    def media_read(self, args=EPISODE):
        path, key = ("/api/episodes", "episodeid[]") if args == EPISODE else ("/api/movies", "radarrid[]")
        return ("GET", path, {key: [str(args["target_id"])]}, None)

    def translation_write(self, args=EPISODE):
        return ("PATCH", "/api/subtitles", {}, self.translation_body(args))

    def hungarian_subtitle(self, *, size=100):
        return {
            "id": 8, "code2": "hu", "path": TARGET_PATH, "forced": False, "hi": False, "file_size": size,
        }

    def test_native_translation_start_and_retry_are_verified_asynchronously(self):
        for operation, args in ((TRANSLATE, EPISODE), (RETRY, MOVIE)):
            with self.subTest(operation=operation, media_type=args["media_type"]):
                self.bazarr.requests.clear()
                del self.subtitles[1:]
                plan = self.plan(operation, args)
                self.assertEqual(plan["review"]["scope"], {
                    "media_type": args["media_type"], "source_language": "en", "target_language": "hu",
                    "provider": "bazarr", "per_job_cost_cap": False,
                    "overwrite_protection": "preflight_only", "retry": operation == RETRY,
                })
                read = self.media_read(args)
                self.assert_bazarr_requests([read])
                self.assertEqual(self.report(CONFIRM, plan)["state"], "accepted")
                self.report(CONFIRM, plan, denied=True)
                expected = [read, read, self.translation_write(args)]
                self.assert_bazarr_requests(expected)
                verify = {"plan_id": plan["plan_id"]}
                self.assertEqual(self.report("action_verify", verify)["state"], "accepted")
                self.subtitles.append(self.hungarian_subtitle(size=0))
                self.assertEqual(self.report("action_verify", verify)["state"], "accepted")
                self.subtitles[-1] = self.hungarian_subtitle()
                self.assertEqual(self.report("action_verify", verify)["state"], "verified")
                self.assert_bazarr_requests(expected + [read] * 3)

    def test_changed_translation_source_invalidates_review(self):
        plan = self.plan(TRANSLATE, EPISODE)
        self.subtitles[0]["id"] = 17
        self.assertEqual(self.report(CONFIRM, plan)["state"], "stale")
        self.assert_bazarr_requests([self.media_read()] * 2)

    def test_translation_rejects_missing_ambiguous_or_excluded_source_and_existing_target(self):
        source = self.subtitles[0]
        for subtitles in (
            [],
            [source, {**source, "id": 9, "path": f"{PRIVATE_ROOT}/Test.eng.srt"}],
            [{**source, "path": None}],
            [source, self.hungarian_subtitle()],
        ):
            with self.subTest(subtitles=subtitles):
                self.subtitles = subtitles
                self.bazarr.requests.clear()
                self.report(TRANSLATE, EPISODE, denied=True)
                self.assert_bazarr_requests([self.media_read()])

    def test_changed_previews_and_ineligible_file_never_dispatch(self):
        warm = self.plan(WARM, MOVIE)
        self.file_preview_id = "e" * 64
        self.assertEqual(self.report(CONFIRM, warm)["state"], "stale")
        self.eligible = False
        self.report(REPAIR, MOVIE, denied=True)
        self.assert_posts(self.flodni, [
            (f"{FLODNI}/preview", {**self.file_body(), "action": action})
            for action in ("retry-warmup", "retry-warmup", "repair")
        ])

    def test_incomplete_receipts_stay_unknown_without_replay_or_fallback(self):
        repair = self.plan(REPAIR, MOVIE)
        self.flodni_override = ProviderResponse(200, {
            **self.file_body(), "preview_id": PREVIEW_ID, "action": "repair",
            "status": "repaired", "replacement_file_index": 3,
        })
        translation = self.plan(TRANSLATE, EPISODE)
        self.bazarr_override = ProviderResponse(503, {"message": PRIVATE})
        for plan in (repair, translation):
            self.assertEqual(self.report(CONFIRM, plan)["state"], "unknown")
            self.assertEqual(self.report("action_verify", {"plan_id": plan["plan_id"]})["state"], "unknown")
            self.report(CONFIRM, plan, denied=True)
        self.assert_posts(self.flodni, [
            (f"{FLODNI}/preview", {**self.file_body(), "action": "repair"}),
        ] * 2 + [(f"{FLODNI}/repair", {**self.file_body(), "preview_id": PREVIEW_ID})])
        reads = [self.media_read()] * 2
        expected = reads + [self.translation_write()]
        self.assert_bazarr_requests(expected)
