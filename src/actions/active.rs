use jiff::Timestamp;
use reqwest::Method;
use serde_json::{Value, json};

use crate::{arr::App, imports, safe::utc_date};

use super::{
    Result, Spec,
    client::Provider,
    engine::Engine,
    journal::{Record, State},
    operation::{Op, Outcome, Prepared},
};

// Flodni returns whole-category library and whole-store health responses.
static LIST: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
const HEALTH: &str = "/api/torrents/health";
const LIBRARY_LIST: &str = "/api/library/list";
const LIBRARY_FILE: &str = "/api/library/file";
const LIBRARY_PROBE: &str = "/api/library/probe";
const SCRAPE: &str = "/api/torrents/scrape";
const SCRAPE_STATUS: &str = "/api/torrents/scrape/status";

fn app(op: Op) -> Result<App> {
    match op {
        Op::ProbeMovie | Op::ScrapeMovie => Ok(App::Radarr),
        Op::ProbeEpisode | Op::ScrapeEpisode => Ok(App::Sonarr),
        _ => Err("invalid flodni action"),
    }
}

fn is_probe(op: Op) -> bool {
    matches!(op, Op::ProbeMovie | Op::ProbeEpisode)
}

fn number(value: &Value, min: i64) -> Result<i64> {
    value
        .as_i64()
        .filter(|n| (min..=i32::MAX as i64).contains(n))
        .ok_or("missing numeric file evidence")
}

fn movie_file_id(item: &Value) -> Result<i64> {
    let direct = item.get("movieFileId").map(|v| number(v, 1)).transpose()?;
    let nested = item["movieFile"]
        .get("id")
        .map(|v| number(v, 1))
        .transpose()?;
    if direct
        .zip(nested)
        .is_some_and(|(first, second)| first != second)
    {
        return Err("conflicting movie file identity");
    }
    direct.or(nested).ok_or("missing movie file identity")
}

fn arr_item_scope(app: App, item: &Value, target: i64) -> Result<Vec<i64>> {
    if number(&item["id"], 1)? != target || item["hasFile"] != true {
        return Err("current Arr file is unconfirmed");
    }
    Ok(match app {
        App::Radarr => vec![number(&item["tmdbId"], 1)?, movie_file_id(item)?],
        App::Sonarr => vec![
            number(&item["seriesId"], 1)?,
            number(&item["seasonNumber"], 0)?,
            number(&item["episodeNumber"], 0)?,
            number(&item["episodeFileId"], 1)?,
        ],
    })
}

fn full_hash(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|hash| hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn valid_path(path: &str) -> bool {
    path.len() <= 4096
        && !path.chars().any(|c| c.is_control() || c == '\\')
        && path
            .strip_prefix('/')
            .unwrap_or(path)
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
}

fn same_basename(value: &Value, name: &str) -> bool {
    value
        .as_str()
        .is_some_and(|path| path.rsplit('/').next() == Some(name))
}

fn check_episode_coordinates(stub: &Value, scope: &[i64]) -> Result<()> {
    if let [_, season, episode, _] = scope {
        for (field, expected) in [("season", *season), ("episode", *episode)] {
            // Flodni omits these fields when the filename has no season or
            // episode token, including season zero for specials.
            if let Some(value) = stub.get(field)
                && number(value, 0)? != expected
            {
                return Err("flodni episode identity mismatch");
            }
        }
    }
    Ok(())
}

struct Stub<'a> {
    physical: &'a str,
    fuse: &'a str,
    size: i64,
    index: i64,
}

fn find_stub<'a>(
    library: &'a Value,
    hash: &str,
    name: &str,
    fuse_root: &str,
    scope: &[i64],
) -> Result<Stub<'a>> {
    let entries = library.as_array().ok_or("invalid flodni library list")?;
    if !entries.iter().all(Value::is_object) {
        return Err("invalid flodni library list");
    }
    // Flodni's cached link index is keyed by basename, independent of torrent.
    // Even a different hash with the same basename makes the link ambiguous.
    let mut matching = entries.iter().filter(|stub| {
        same_basename(&stub["path"], name) || same_basename(&stub["fuse_path"], name)
    });
    let stub = matching.next().ok_or("flodni library stub missing")?;
    if matching.next().is_some() {
        return Err("ambiguous flodni library stub");
    }
    if stub["linked"] != true
        || !full_hash(&stub["hash"]).is_some_and(|h| h.eq_ignore_ascii_case(hash))
    {
        return Err("flodni library link is unconfirmed");
    }
    let physical = stub["path"]
        .as_str()
        .filter(|path| valid_path(path))
        .ok_or("invalid flodni library path")?;
    let fuse = stub["fuse_path"]
        .as_str()
        .filter(|path| {
            valid_path(path)
                && path
                    .split_once('/')
                    .is_some_and(|(root, _)| root == fuse_root)
                && (physical == *path
                    || physical
                        .strip_suffix(path)
                        .is_some_and(|parent| parent.ends_with('/')))
        })
        .ok_or("invalid flodni fuse path")?;
    if !same_basename(&stub["fuse_path"], name)
        || !name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("mkv"))
    {
        return Err("flodni library basename mismatch");
    }
    let size = stub["size"]
        .as_i64()
        .filter(|size| *size > 0)
        .ok_or("missing flodni file size")?;
    check_episode_coordinates(stub, scope)?;
    Ok(Stub {
        physical,
        fuse,
        size,
        index: number(&stub["file_index"], 1)?,
    })
}

fn corroborate_stub(
    file: &Value,
    hash: &str,
    kind: &str,
    stub: &Stub<'_>,
    scope: &[i64],
) -> Result<()> {
    let observed = &file["stub"];
    if !full_hash(&file["hash"]).is_some_and(|h| h.eq_ignore_ascii_case(hash))
        || number(&file["file_index"], 1)? != stub.index
        || observed["type"] != kind
        || observed["path"] != stub.physical
        || observed["fuse_path"] != stub.fuse
        || observed["size"].as_i64() != Some(stub.size)
    {
        return Err("flodni file identity mismatch");
    }
    check_episode_coordinates(observed, scope)
}

pub(super) async fn resolve_target(spec: Spec, engine: &Engine) -> Result<Prepared> {
    let app = app(spec.op)?;
    let (arr_name, resource, history_filter, list_type, stub_type) = match app {
        App::Radarr => ("radarr", "movie", "movieIds", "movies", "movie"),
        App::Sonarr => ("sonarr", "episode", "episodeId", "tv", "tv"),
    };
    let arr = engine.provider(arr_name)?;
    let flodni = engine.provider("flodni")?;
    let item = arr
        .get(&format!("/api/v3/{resource}/{}", spec.target), &[])
        .await?;
    let mut scope = arr_item_scope(app, &item, spec.target)?;
    let history_params = [
        ("page", "1".into()),
        ("pageSize", "10".into()),
        ("sortKey", "date".into()),
        ("sortDirection", "descending".into()),
        (history_filter, spec.target.to_string()),
        ("eventType", "3".into()),
    ];
    let history = arr.get("/api/v3/history", &history_params).await?;
    let file_id = scope.last().copied().ok_or("missing current file ID")?;
    let (hash, name) = imports::action_identity(&history, app, spec.target as u32, file_id as u32)?;
    let hash = hash.to_ascii_lowercase();
    // The pinned API lists the entire category. Admit one large lookup at a time.
    let _slot = LIST
        .try_acquire()
        .map_err(|_| "another library lookup is active")?;
    let library = flodni
        .get(LIBRARY_LIST, &[("type", list_type.into())])
        .await?;
    let stub = find_stub(&library, &hash, &name, list_type, &scope)?;
    let file = flodni
        .get(
            LIBRARY_FILE,
            &[
                ("hash", hash.clone()),
                ("file_index", stub.index.to_string()),
            ],
        )
        .await?;
    corroborate_stub(&file, &hash, stub_type, &stub, &scope)?;
    scope.push(stub.index);
    Ok(Prepared {
        scope,
        evidence: json!({"hash":hash,"path":stub.physical,"fuse_path":stub.fuse,"size":stub.size}),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PassState {
    Running,
    Done(i64),
}

struct Pass<'a> {
    id: i64,
    started_at: i64,
    state: PassState,
    trigger: &'a str,
    scope: &'a str,
    torrents: u64,
    counts: [u64; 3],
}

fn start_time(value: &Value) -> Option<i64> {
    // The pinned server emits second-precision UTC. Never truncate a
    // fractional timestamp into an apparent match with a different run.
    let text = utc_date(value)?;
    if text.len() != 20 || !text.ends_with('Z') {
        return None;
    }
    let seconds = text.parse::<Timestamp>().ok()?.as_second();
    (seconds > 0).then_some(seconds)
}

fn run_id(value: &Value) -> Option<i64> {
    value["run_id"].as_i64().filter(|id| *id > 0)
}

fn scrape_pass(value: &Value) -> Option<Pass<'_>> {
    let id = run_id(value)?;
    let started_at = start_time(&value["started_at"])?;
    let finished_at = value.get("finished_at")?;
    let state = match value["state"].as_str()? {
        "running" if finished_at.is_null() => PassState::Running,
        "done" => {
            let finished_at = start_time(finished_at).filter(|time| *time >= started_at)?;
            PassState::Done(finished_at)
        }
        _ => return None,
    };
    let trigger = value["trigger"].as_str()?;
    let scope = value["scope"].as_str()?;
    if !matches!(trigger, "manual" | "schedule" | "evidence") || !matches!(scope, "one" | "all") {
        return None;
    }
    let torrents = value["torrents"].as_u64()?;
    let counts = [
        value["ok"].as_u64()?,
        value["errors"].as_u64()?,
        value["skipped"].as_u64()?,
    ];
    let accounted = counts[0].checked_add(counts[1])?.checked_add(counts[2])?;
    if accounted > torrents {
        return None;
    }
    Some(Pass {
        id,
        started_at,
        state,
        trigger,
        scope,
        torrents,
        counts,
    })
}

struct ScrapeStatus<'a> {
    latest: Option<Pass<'a>>,
    previous: Option<Pass<'a>>,
}

fn scrape_status(value: &Value) -> Option<ScrapeStatus<'_>> {
    let previous = value.get("previous")?;
    if value["state"] == "none" && previous.is_null() && value.get("run_id").is_none() {
        return Some(ScrapeStatus {
            latest: None,
            previous: None,
        });
    }
    let latest = scrape_pass(value)?;
    let previous = if previous.is_null() {
        None
    } else {
        let prior = scrape_pass(previous)?;
        let PassState::Done(finished_at) = prior.state else {
            return None;
        };
        if prior.id >= latest.id || finished_at > latest.started_at {
            return None;
        }
        Some(prior)
    };
    Some(ScrapeStatus {
        latest: Some(latest),
        previous,
    })
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    let prepared = resolve_target(spec, engine).await?;
    if !is_probe(spec.op) {
        let value = engine.provider("flodni")?.get(SCRAPE_STATUS, &[]).await?;
        let status = scrape_status(&value).ok_or("invalid tracker scrape status")?;
        if status
            .latest
            .is_some_and(|pass| pass.state == PassState::Running)
        {
            return Err("tracker scrape is busy");
        }
    }
    Ok(prepared)
}

fn probe_outcome(status: u16, value: &Value, hash: &str) -> Outcome {
    if status == 429 {
        return Outcome::new(State::Failed, "probe_busy");
    }
    if status == 200 && full_hash(&value["hash"]) == Some(hash) {
        match (value["outcome"].as_str(), value["reason"].as_str()) {
            (Some("served"), Some("verified")) => {
                return Outcome::new(State::Verified, "probe_served");
            }
            (Some("failed"), Some("no_peers" | "timeout")) => {
                return Outcome::new(State::Failed, "probe_failed");
            }
            (Some("inconclusive"), Some("busy")) => {
                return Outcome::new(State::Unknown, "probe_busy");
            }
            _ => {}
        }
    }
    Outcome::new(State::Unknown, "probe_inconclusive")
}

async fn dispatch_probe(provider: &Provider, hash: &str, fresh: &Prepared) -> Result<Outcome> {
    let fuse_path = fresh.evidence["fuse_path"]
        .as_str()
        .ok_or("missing flodni fuse path")?;
    let body = json!({"hash":hash,"fuse_path":fuse_path});
    Ok(
        match provider
            .send(Method::POST, LIBRARY_PROBE, &[], Some(&body))
            .await
        {
            Ok((status, value)) => probe_outcome(status, &value, hash),
            Err(_) => Outcome::new(State::Unknown, "probe_inconclusive"),
        },
    )
}

fn scrape_outcome(state: State, job: i64, started_at: i64, note: &'static str) -> Outcome {
    Outcome {
        delivery: None,
        state,
        job: Some(job),
        job_started_at: Some(started_at),
        note,
    }
}

fn scrape_ack(status: u16, value: &Value) -> Outcome {
    if status == 409 {
        return Outcome::new(State::Failed, "scrape_busy");
    }
    if status == 202
        && let (Some(job), Some(started_at)) = (run_id(value), start_time(&value["started_at"]))
    {
        return scrape_outcome(State::Accepted, job, started_at, "scrape_acknowledged");
    }
    Outcome::new(State::Unknown, "scrape_inconclusive")
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
    app(spec.op)?;
    let provider = engine.provider("flodni")?;
    let hash = full_hash(&fresh.evidence["hash"]).ok_or("missing flodni file hash")?;
    if is_probe(spec.op) {
        return dispatch_probe(provider, hash, &fresh).await;
    }
    // Supplying a validated hash is mandatory: an omitted hash starts a full pass.
    let response = provider
        .send(Method::POST, SCRAPE, &[("hash", hash.into())], None)
        .await;
    Ok(match response {
        Ok((status, value)) => scrape_ack(status, &value),
        Err(_) => Outcome::new(State::Unknown, "scrape_inconclusive"),
    })
}

fn matching_pass(value: &Value, job: i64, started_at: i64) -> Option<Pass<'_>> {
    let status = scrape_status(value)?;
    status
        .latest
        .into_iter()
        .chain(status.previous)
        .find(|pass| {
            pass.id == job
                && pass.started_at == started_at
                && pass.trigger == "manual"
                && pass.scope == "one"
                && pass.torrents == 1
        })
}

fn scrape_verdict(value: &Value, job: i64, started_at: i64) -> Outcome {
    let outcome = |state, note| scrape_outcome(state, job, started_at, note);
    let matched = matching_pass(value, job, started_at);
    let Some(pass) = matched else {
        return outcome(State::Unknown, "scrape_inconclusive");
    };
    match (pass.state, pass.counts) {
        (PassState::Running, _) => outcome(State::Running, "scrape_running"),
        (PassState::Done(_), [1, 0, 0]) => outcome(State::Verified, "scrape_completed"),
        (PassState::Done(_), [0, 1, 0]) => outcome(State::Failed, "scrape_failed"),
        (PassState::Done(_), [0, 0, 1]) => outcome(State::Unknown, "scrape_skipped"),
        _ => outcome(State::Unknown, "scrape_inconclusive"),
    }
}

fn receipt_matches(health: &Value, hash: &str, pass: &Pass<'_>) -> bool {
    let PassState::Done(finished_at) = pass.state else {
        return false;
    };
    let Some(rows) = health["torrents"].as_array() else {
        return false;
    };
    if health["total"].as_u64() != Some(rows.len() as u64) {
        return false;
    }
    let mut matching = rows
        .iter()
        .filter(|row| full_hash(&row["hash"]).is_some_and(|h| h.eq_ignore_ascii_case(hash)));
    let (Some(row), None) = (matching.next(), matching.next()) else {
        return false;
    };
    let detail = &row["scrape"];
    run_id(detail) == Some(pass.id)
        && start_time(&detail["scraped_at"])
            .is_some_and(|at| (pass.started_at..=finished_at).contains(&at))
        && match pass.counts {
            [1, 0, 0] => detail.get("error") == Some(&Value::Null),
            [0, 1, 0] => detail["error"]
                .as_str()
                .is_some_and(|error| !error.trim().is_empty()),
            _ => false,
        }
}

// The aggregate status has no torrent identity and run IDs reset on restart.
async fn corroborate_pass(engine: &Engine, record: &Record, pass: &Pass<'_>) -> Result<bool> {
    let observed = resolve_target(record.spec, engine).await?;
    engine.check_binding(record, &observed)?;
    let hash = full_hash(&observed.evidence["hash"]).ok_or("missing torrent identity")?;
    let _slot = LIST
        .try_acquire()
        .map_err(|_| "another library lookup is active")?;
    let health = engine.provider("flodni")?.get(HEALTH, &[]).await?;
    Ok(receipt_matches(&health, hash, pass))
}

pub(super) async fn verify(spec: Spec, engine: &Engine, record: &Record) -> Result<Outcome> {
    app(spec.op)?;
    if is_probe(spec.op) {
        // Swarm failure records are shared with other readers and cannot
        // establish the verdict of our interrupted synchronous probe.
        return Ok(Outcome::new(State::Unknown, "probe_inconclusive"));
    }
    let (Some(job), Some(started_at)) = (record.job, record.job_started_at) else {
        return Ok(Outcome::new(State::Unknown, "scrape_inconclusive"));
    };
    let value = engine.provider("flodni")?.get(SCRAPE_STATUS, &[]).await?;
    let verdict = scrape_verdict(&value, job, started_at);
    if matches!(verdict.state, State::Verified | State::Failed) {
        let pass = matching_pass(&value, job, started_at).ok_or("missing scrape receipt")?;
        if !corroborate_pass(engine, record, &pass)
            .await
            .unwrap_or(false)
        {
            return Ok(scrape_outcome(
                State::Unknown,
                job,
                started_at,
                "scrape_target_unconfirmed",
            ));
        }
    }
    Ok(verdict)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";
    const OTHER_HASH: &str = "abcdef0123456789abcdef0123456789abcdef01";
    const NAME: &str = "Show.S01E02.mkv";
    const START: &str = "2026-12-13T10:01:00Z";
    const FINISH: &str = "2026-12-13T10:01:04Z";

    fn episode_stub() -> Value {
        json!({
            "hash": HASH, "path": "/stub/tv/Show/Show.S01E02.mkv",
            "fuse_path": "tv/Show/Show.S01E02.mkv", "size": 1234,
            "linked": true, "file_index": 3, "season": 1, "episode": 2,
        })
    }

    fn pass(id: i64, started: &str) -> Value {
        json!({
            "run_id": id, "started_at": started, "finished_at": FINISH,
            "state": "done", "trigger": "manual", "scope": "one",
            "torrents": 1, "ok": 1, "errors": 0, "skipped": 0,
            "previous": null,
        })
    }

    #[test]
    fn arr_current_file_requires_matching_item_and_consistent_file_ids() {
        let mut movie = json!({"id":10, "tmdbId":20, "hasFile":true, "movieFile":{"id":30}});
        assert_eq!(arr_item_scope(App::Radarr, &movie, 10), Ok(vec![20, 30]));
        assert!(arr_item_scope(App::Radarr, &movie, 11).is_err());
        movie["movieFileId"] = json!(31);
        assert!(arr_item_scope(App::Radarr, &movie, 10).is_err());
        movie["movieFileId"] = json!(30);
        movie["hasFile"] = json!(false);
        assert!(arr_item_scope(App::Radarr, &movie, 10).is_err());
        let episode = json!({
            "id":10, "seriesId":20, "hasFile":true, "seasonNumber":0,
            "episodeNumber":2, "episodeFileId":30,
        });
        assert_eq!(
            arr_item_scope(App::Sonarr, &episode, 10),
            Ok(vec![20, 0, 2, 30])
        );
    }

    #[test]
    fn stub_requires_unique_linked_file_with_safe_paths_and_positive_index() {
        let original = episode_stub();
        let scope = [123, 1, 2, 45];
        let mut other = episode_stub();
        other["hash"] = json!(OTHER_HASH);
        assert!(find_stub(&json!([original, other]), HASH, NAME, "tv", &scope).is_err());
        assert!(find_stub(&json!([other]), HASH, NAME, "tv", &scope).is_err());
        let list = json!([original]);
        let observed = find_stub(&list, HASH, NAME, "tv", &scope).unwrap();
        assert_eq!(observed.index, 3);

        assert!(find_stub(&json!([original, original]), HASH, NAME, "tv", &scope).is_err());
        assert!(find_stub(&list, HASH, NAME, "movies", &scope).is_err());
        assert!(find_stub(&list, HASH, NAME, "tv", &[123, 1, 3, 45]).is_err());
        for (field, invalid) in [
            ("linked", json!(false)),
            ("linked", Value::Null),
            ("file_index", json!(0)),
            ("fuse_path", json!("/tv/Show/Show.S01E02.mkv")),
            ("fuse_path", json!("tv/Other/Show.S01E02.mkv")),
            ("fuse_path", json!("tv/../Show/Show.S01E02.mkv")),
            ("path", json!("/stub/tv/../tv/Show/Show.S01E02.mkv")),
            ("size", json!(0)),
        ] {
            let mut item = original.clone();
            item[field] = invalid;
            assert!(
                find_stub(&json!([item]), HASH, NAME, "tv", &scope).is_err(),
                "{field}"
            );
        }
    }

    #[test]
    fn corroboration_requires_exact_file_key_and_stub_data() {
        let scope = [123, 1, 2, 45];
        let original = episode_stub();
        let list = json!([original]);
        let observed = find_stub(&list, HASH, NAME, "tv", &scope).unwrap();
        let mut file = json!({"hash":HASH, "file_index":3, "stub":original});
        file["stub"]["type"] = json!("tv");
        assert!(corroborate_stub(&file, HASH, "tv", &observed, &scope).is_ok());
        assert!(corroborate_stub(&file, OTHER_HASH, "tv", &observed, &scope).is_err());
        for (field, invalid) in [
            ("type", json!("movie")),
            ("size", json!(1235)),
            ("path", json!("/other/tv/Show/Show.S01E02.mkv")),
            ("fuse_path", json!("tv/Other/Show.S01E02.mkv")),
            ("episode", json!(3)),
        ] {
            let mut changed = file.clone();
            changed["stub"][field] = invalid;
            assert!(
                corroborate_stub(&changed, HASH, "tv", &observed, &scope).is_err(),
                "{field}"
            );
        }
        file["file_index"] = json!(4);
        assert!(corroborate_stub(&file, HASH, "tv", &observed, &scope).is_err());
    }

    #[test]
    fn probe_classifies_only_exact_verdicts_for_its_hash() {
        for (status, observed_hash, outcome, reason, state, note) in [
            (
                200,
                HASH,
                "served",
                "verified",
                State::Verified,
                "probe_served",
            ),
            (
                200,
                HASH,
                "failed",
                "timeout",
                State::Failed,
                "probe_failed",
            ),
            (
                200,
                HASH,
                "failed",
                "no_peers",
                State::Failed,
                "probe_failed",
            ),
            (
                200,
                HASH,
                "inconclusive",
                "busy",
                State::Unknown,
                "probe_busy",
            ),
            (429, HASH, "", "", State::Failed, "probe_busy"),
            (
                503,
                HASH,
                "served",
                "verified",
                State::Unknown,
                "probe_inconclusive",
            ),
            (
                200,
                OTHER_HASH,
                "served",
                "verified",
                State::Unknown,
                "probe_inconclusive",
            ),
            (
                200,
                HASH,
                "failed",
                "unavailable",
                State::Unknown,
                "probe_inconclusive",
            ),
            (
                200,
                HASH,
                "served",
                "cached",
                State::Unknown,
                "probe_inconclusive",
            ),
            (
                200,
                HASH,
                "inconclusive",
                "partial",
                State::Unknown,
                "probe_inconclusive",
            ),
        ] {
            let value = json!({"hash":observed_hash, "outcome":outcome, "reason":reason});
            let result = probe_outcome(status, &value, HASH);
            assert_eq!(result.state, state);
            assert_eq!(result.note, note);
            assert_eq!(result.job, None);
        }
    }

    #[test]
    fn scrape_ack_binds_the_run_id_to_its_start_time() {
        let value = json!({"run_id":5, "started_at":START});
        let outcome = scrape_ack(202, &value);
        assert_eq!(outcome.state, State::Accepted);
        assert_eq!(outcome.job, Some(5));
        assert_eq!(outcome.job_started_at, start_time(&json!(START)));
        assert_eq!(scrape_ack(409, &value).note, "scrape_busy");
        assert_eq!(scrape_ack(200, &value).state, State::Unknown);
        for value in [
            json!({"run_id":0, "started_at":START}),
            json!({"run_id":5}),
            json!({"run_id":5, "started_at":"2026-12-13T10:01:00.001Z"}),
        ] {
            assert_eq!(scrape_ack(202, &value).state, State::Unknown);
        }
    }

    #[test]
    fn exact_torrent_receipt_corroborates_a_finished_pass() {
        let start = start_time(&json!(START)).unwrap();
        let data = pass(5, START);
        let pass = matching_pass(&data, 5, start).unwrap();
        let row = json!({"hash":HASH,"scrape":{"scraped_at":FINISH,"run_id":5,"error":null}});
        let mut health = json!({"total":1,"torrents":[row]});
        assert!(receipt_matches(&health, HASH, &pass));
        assert!(!receipt_matches(&health, OTHER_HASH, &pass));
        health["torrents"][0]["scrape"]["error"] = json!("failure");
        assert!(!receipt_matches(&health, HASH, &pass));
        health["total"] = json!(2);
        health["torrents"] = json!([row, row]);
        assert!(!receipt_matches(&health, HASH, &pass));
    }

    #[test]
    fn scrape_requires_exact_receipt_manual_scope_and_consistent_tallies() {
        let started = start_time(&json!(START)).unwrap();
        let completed = pass(5, START);
        assert_eq!(
            scrape_verdict(&completed, 5, started).state,
            State::Verified
        );
        assert_eq!(scrape_verdict(&completed, 6, started).state, State::Unknown);
        assert_eq!(
            scrape_verdict(&completed, 5, started - 1).state,
            State::Unknown
        );
        for (key, bad) in [
            ("torrents", json!(2)),
            ("errors", json!(1)),
            ("ok", json!(0)),
            ("ok", json!("1")),
            ("scope", json!("all")),
            ("trigger", json!("evidence")),
            ("finished_at", json!("2026-12-13T10:00:59Z")),
        ] {
            let mut changed = completed.clone();
            changed[key] = bad;
            assert_eq!(
                scrape_verdict(&changed, 5, started).state,
                State::Unknown,
                "{key}"
            );
        }
        let mut error = completed.clone();
        error["ok"] = json!(0);
        error["errors"] = json!(1);
        assert_eq!(scrape_verdict(&error, 5, started).note, "scrape_failed");
        let mut skipped = completed.clone();
        skipped["ok"] = json!(0);
        skipped["skipped"] = json!(1);
        assert_eq!(scrape_verdict(&skipped, 5, started).note, "scrape_skipped");
        let mut running = completed;
        running["state"] = json!("running");
        running["ok"] = json!(0);
        running["finished_at"] = Value::Null;
        assert_eq!(scrape_verdict(&running, 5, started).state, State::Running);
    }

    #[test]
    fn scrape_can_verify_a_retained_previous_pass_but_never_infer_a_lost_run() {
        let started = start_time(&json!(START)).unwrap();
        let mut latest = pass(6, "2026-12-13T10:02:00Z");
        latest["finished_at"] = json!("2026-12-13T10:02:03Z");
        latest["trigger"] = json!("schedule");
        latest["scope"] = json!("all");
        latest["previous"] = pass(5, START);
        assert_eq!(scrape_verdict(&latest, 5, started).state, State::Verified);
        latest["previous"]["finished_at"] = json!("2026-12-13T10:02:01Z");
        assert_eq!(scrape_verdict(&latest, 5, started).state, State::Unknown);
        latest["previous"] = Value::Null;
        assert_eq!(scrape_verdict(&latest, 5, started).state, State::Unknown);
        let fresh = json!({"state":"none", "previous":null});
        assert!(scrape_status(&fresh).unwrap().latest.is_none());
        assert_eq!(scrape_verdict(&fresh, 5, started).state, State::Unknown);
    }
}
