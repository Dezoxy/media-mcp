"""Exercise guarded provider previews and exact writes using synthetic imports."""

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
RETRY_ARGS = {"target_id": 20}
FLODNI = "/api/library/file-action"
LINGARR = "/api/GuardedTranslation"
LINGARR_KEY = "synthetic-guarded-lingarr-key"
PREVIEW_ID = "c" * 64
FINGERPRINT = "d" * 64
CONFIRM = "action_confirm_execute"


class MediaActionGuarded(ActionServer):
    def setUp(self):
        super().setUp()
        self.movie = ArrImport(self, "radarr", "movie", 12, 21, MOVIE_HASH, MOVIE_FILE)
        self.sonarr = ArrImport(self, "sonarr", "episode", 19, 22, MOVIE_HASH, MOVIE_FILE)
        self.file = stub(MOVIE_HASH, "movies", MOVIE_FILE, 1)
        self.file_preview_id = PREVIEW_ID
        self.trans_fingerprint = FINGERPRINT
        self.model = "test-model"
        self.eligible = True
        self.flodni_override = None
        self.lingarr_override = None
        self.flodni = self.mock_provider(self.respond_flodni)
        self.lingarr = self.mock_provider(self.respond_lingarr)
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
                lingarr={"url": self.lingarr.url, "api_key_file": self.secret_file("lingarr.key", LINGARR_KEY)},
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

    def respond_lingarr(self, req):
        if req.headers.get("x-api-key") != LINGARR_KEY or req.method != "POST" or req.query:
            return ProviderResponse(401, {})
        data = req.json()
        for action, expected in (
            ("start", {"id": 19, "mediaType": "Episode"}), ("retry", {"id": 20}),
        ):
            report = {
                "id": expected["id"], "mediaType": "Episode",
                "provider": "openai", "model": self.model,
                "sourceLanguage": "en", "targetLanguage": "hu", "fingerprint": self.trans_fingerprint,
            }
            if req.path == f"{LINGARR}/{action}/preview" and data == expected:
                return ProviderResponse(200, report)
            if req.path == f"{LINGARR}/{action}" and data == {
                **expected, "fingerprint": self.trans_fingerprint,
            }:
                return self.lingarr_override or ProviderResponse(200, {**report, "status": "completed"})
        return ProviderResponse(404, {"message": PRIVATE})

    def assert_private(self, wire):
        for marker in (
            ACTION_TOKEN, FLODNI_KEY, LINGARR_KEY, self.movie.key, self.sonarr.key, PRIVATE,
            PRIVATE_ROOT, MOVIE_FILE, MOVIE_HASH, PREVIEW_ID, FINGERPRINT,
            self.flodni.url, self.lingarr.url,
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

    def test_exact_openai_translation_start_and_retry(self):
        expected = []
        for operation, args, action, body in (
            (TRANSLATE, EPISODE, "start", {"id": 19, "mediaType": "Episode"}),
            (RETRY, RETRY_ARGS, "retry", {"id": 20}),
        ):
            with self.subTest(operation=operation):
                plan = self.plan(operation, args)
                self.assertEqual(plan["review"]["scope"], {
                    "media_type": "episode", "source_language": "en", "target_language": "hu",
                    "provider": "openai", "per_job_cost_cap": False, "overwrite": False,
                })
                expected.append((f"{LINGARR}/{action}/preview", body))
                self.assert_posts(self.lingarr, expected)
                self.assertEqual(self.report(CONFIRM, plan)["state"], "verified")
                self.report(CONFIRM, plan, denied=True)
                expected += [
                    (f"{LINGARR}/{action}/preview", body),
                    (f"{LINGARR}/{action}", {**body, "fingerprint": FINGERPRINT}),
                ]
                self.assert_posts(self.lingarr, expected)

    def test_model_change_invalidates_review_even_if_fingerprint_is_reused(self):
        plan = self.plan(TRANSLATE, EPISODE)
        self.model = "changed-model"
        self.assertEqual(self.report(CONFIRM, plan)["state"], "stale")
        self.assert_posts(self.lingarr, [
            (f"{LINGARR}/start/preview", {"id": 19, "mediaType": "Episode"})
        ] * 2)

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

        retry = self.plan(RETRY, RETRY_ARGS)
        self.trans_fingerprint = "f" * 64
        self.assertEqual(self.report(CONFIRM, retry)["state"], "stale")
        self.assert_posts(self.lingarr, [(f"{LINGARR}/retry/preview", {"id": 20})] * 2)

    def test_different_model_in_completed_receipt_stays_unknown(self):
        plan = self.plan(TRANSLATE, EPISODE)
        self.lingarr_override = ProviderResponse(200, {
            "id": 19, "mediaType": "Episode", "status": "completed",
            "sourceLanguage": "en", "targetLanguage": "hu", "fingerprint": FINGERPRINT,
            "provider": "openai", "model": "changed-model",
        })
        self.assertEqual(self.report(CONFIRM, plan)["state"], "unknown")
        self.report(CONFIRM, plan, denied=True)
        self.assertEqual(sum(r.path == f"{LINGARR}/start" for r in self.lingarr.requests), 1)

    def test_incomplete_receipts_stay_unknown_without_replay_or_fallback(self):
        repair = self.plan(REPAIR, MOVIE)
        self.flodni_override = ProviderResponse(200, {
            **self.file_body(), "preview_id": PREVIEW_ID, "action": "repair",
            "status": "repaired", "replacement_file_index": 3,
        })
        translation = self.plan(TRANSLATE, EPISODE)
        self.lingarr_override = ProviderResponse(503, {"message": PRIVATE})
        for plan in (repair, translation):
            self.assertEqual(self.report(CONFIRM, plan)["state"], "unknown")
            self.assertEqual(self.report("action_verify", {"plan_id": plan["plan_id"]})["state"], "unknown")
            self.report(CONFIRM, plan, denied=True)
        self.assert_posts(self.flodni, [
            (f"{FLODNI}/preview", {**self.file_body(), "action": "repair"}),
        ] * 2 + [(f"{FLODNI}/repair", {**self.file_body(), "preview_id": PREVIEW_ID})])
        start = {"id": 19, "mediaType": "Episode"}
        self.assert_posts(self.lingarr, [
            (f"{LINGARR}/start/preview", start),
        ] * 2 + [(f"{LINGARR}/start", {**start, "fingerprint": FINGERPRINT})])
