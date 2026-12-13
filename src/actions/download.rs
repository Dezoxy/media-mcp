use std::{
    collections::{BTreeMap, hash_map::RandomState},
    hash::BuildHasher,
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};

use reqwest::Method;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    Result, Spec,
    engine::Engine,
    journal::{Record, State},
    operation::{Op, Outcome, Prepared},
    subtitles,
};

const MAX_RETURNED: usize = 50;
const MAX_CACHED: usize = 500;
const TTL: Duration = Duration::from_secs(300);
const MAX_ID: i64 = i32::MAX as i64;

pub(super) struct Candidates(Mutex<Cache>);

struct Cache {
    entries: BTreeMap<i64, Candidate>,
    next_id: i64,
}

impl Default for Candidates {
    fn default() -> Self {
        // Offset IDs across restarts without making them authorization tokens.
        let next_id = (RandomState::new().hash_one(()) % MAX_ID as u64) as i64 + 1;
        Self(Mutex::new(Cache {
            next_id,
            entries: BTreeMap::new(),
        }))
    }
}

#[derive(Clone)]
struct Candidate {
    search: Spec,
    target: [u8; 32],
    expires: Instant,
    provider: String,
    handle: String,
    score: Option<u64>,
    language: String,
    forced: bool,
    hi: bool,
    original_format: bool,
}

fn language(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|code| {
            let mut parts = code.split('-');
            code.len() <= 16
                && parts.next().is_some_and(|base| {
                    (2..=3).contains(&base.len())
                        && base.bytes().all(|byte| byte.is_ascii_alphabetic())
                })
                && parts.all(|part| {
                    (2..=8).contains(&part.len())
                        && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
                })
        })
        .ok_or("invalid subtitle language")
}

fn flag(entry: &Value, key: &str) -> Result<bool> {
    match entry[key].as_str() {
        Some("True") => Ok(true),
        Some("False") => Ok(false),
        _ => Err("invalid subtitle candidate flag"),
    }
}

fn token(flag: bool) -> &'static str {
    if flag { "True" } else { "False" }
}

fn target_hash(scope: &[i64], evidence: &Value) -> Result<[u8; 32]> {
    let bytes = serde_json::to_vec(&(scope, evidence)).map_err(|_| "invalid subtitle identity")?;
    Ok(Sha256::digest(bytes).into())
}

impl Candidate {
    fn from_search(
        search: Spec,
        target: [u8; 32],
        expires: Instant,
        entry: &Value,
    ) -> Result<Self> {
        let provider = subtitles::required_text(entry, "provider", 48)?;
        if !provider
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        {
            return Err("invalid subtitle provider name");
        }
        let handle = subtitles::required_text(entry, "subtitle", 512)?;
        if handle.chars().any(char::is_control) {
            return Err("invalid subtitle candidate handle");
        }
        Ok(Self {
            search,
            target,
            expires,
            provider: provider.to_owned(),
            handle: handle.to_owned(),
            score: entry["score"].as_u64().filter(|n| *n <= 100),
            language: language(&entry["language"])?.to_owned(),
            forced: flag(entry, "forced")?,
            hi: flag(entry, "hearing_impaired")?,
            original_format: flag(entry, "original_format")?,
        })
    }
}

impl Candidates {
    pub fn store(&self, search: Spec, fresh: &Prepared, entries: &[Value]) -> Result<Vec<Value>> {
        let target = target_hash(&fresh.scope, &fresh.evidence[0])?;
        let expires = Instant::now() + TTL;
        let candidates = entries
            .iter()
            .filter_map(|entry| Candidate::from_search(search, target, expires, entry).ok())
            .take(MAX_RETURNED);
        let mut cache = self
            .0
            .lock()
            .map_err(|_| "subtitle candidate cache unavailable")?;
        let now = Instant::now();
        cache.entries.retain(|_, candidate| candidate.expires > now);
        let mut options = Vec::new();
        for candidate in candidates {
            if cache.entries.len() >= MAX_CACHED {
                break;
            }
            if cache.entries.values().any(|existing| {
                existing.search == search
                    && existing.target == target
                    && existing.provider == candidate.provider
                    && existing.handle == candidate.handle
            }) {
                continue;
            }
            let id = cache.next_id;
            cache.next_id = id % MAX_ID + 1;
            if cache.entries.contains_key(&id) {
                continue;
            }
            options.push(json!({
                "candidate_id": id, "score":candidate.score, "provider":candidate.provider, "language":candidate.language,
                "forced":candidate.forced, "hearing_impaired":candidate.hi,
                "original_format":candidate.original_format,
            }));
            cache.entries.insert(id, candidate);
        }
        Ok(options)
    }

    fn access(&self, spec: Spec, consume: bool) -> Result<Candidate> {
        let (search, id) = selection(spec)?;
        let mut cache = self
            .0
            .lock()
            .map_err(|_| "subtitle candidate cache unavailable")?;
        let now = Instant::now();
        cache.entries.retain(|_, candidate| candidate.expires > now);
        let candidate = cache
            .entries
            .get(&id)
            .filter(|candidate| candidate.search == search)
            .ok_or("subtitle candidate unavailable or expired")?;
        let candidate = candidate.clone();
        if consume {
            cache.entries.remove(&id);
        }
        Ok(candidate)
    }
}

fn selection(spec: Spec) -> Result<(Spec, i64)> {
    let value = spec
        .param
        .filter(|value| (2..=MAX_ID * 2 + 1).contains(value))
        .filter(|_| spec.op == Op::Download)
        .ok_or("invalid subtitle candidate selection")?;
    let op = if value % 2 == 0 {
        Op::SubtitleMovie
    } else {
        Op::SubtitleEpisode
    };
    Ok((
        Spec {
            op,
            target: spec.target,
            param: None,
        },
        value / 2,
    ))
}

fn public_scope(candidate: &Candidate) -> Vec<i64> {
    // Store bounded numeric language bytes and flags alongside a target digest.
    let mut scope = vec![
        i64::from(candidate.forced),
        i64::from(candidate.hi),
        i64::from(candidate.original_format),
    ];
    scope.extend(candidate.language.bytes().map(i64::from));
    scope.push(0);
    for chunk in candidate.target.as_chunks::<4>().0 {
        scope.push(
            chunk
                .iter()
                .fold(0_i64, |value, byte| value * 256 + i64::from(*byte)),
        );
    }
    scope
}

struct Scope {
    forced: bool,
    hi: bool,
    original_format: bool,
    language: String,
    target: [u8; 32],
}

fn parse_scope(scope: &[i64]) -> Result<Scope> {
    let [
        forced @ (0 | 1),
        hi @ (0 | 1),
        original_format @ (0 | 1),
        rest @ ..,
    ] = scope
    else {
        return Err("invalid subtitle approval scope");
    };
    let split = rest
        .iter()
        .position(|byte| *byte == 0)
        .ok_or("invalid subtitle scope")?;
    let language_bytes = rest[..split]
        .iter()
        .copied()
        .map(u8::try_from)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| "invalid subtitle scope")?;
    let language_value =
        json!(String::from_utf8(language_bytes).map_err(|_| "invalid subtitle scope")?);
    let language = language(&language_value)?.to_owned();
    let digest = &rest[split + 1..];
    if digest.len() != 8 {
        return Err("invalid subtitle scope");
    }
    let mut target = [0; 32];
    for (chunk, value) in target.as_chunks_mut::<4>().0.iter_mut().zip(digest) {
        chunk.copy_from_slice(
            &u32::try_from(*value)
                .map_err(|_| "invalid subtitle scope")?
                .to_be_bytes(),
        );
    }
    Ok(Scope {
        forced: *forced == 1,
        hi: *hi == 1,
        original_format: *original_format == 1,
        language,
        target,
    })
}

pub(super) fn summary(spec: Spec, scope: &[i64]) -> Result<Value> {
    let (search, id) = selection(spec)?;
    let media_type = if search.op == Op::SubtitleMovie {
        "movie"
    } else {
        "episode"
    };
    // Previously journaled guarded plans remain readable after upgrading.
    let [language, forced @ (0 | 1), hi @ (0 | 1)] = scope else {
        let scope = parse_scope(scope)?;
        return Ok(json!({
            "media_type":media_type, "candidate_id":id, "language":scope.language, "forced":scope.forced,
            "hearing_impaired":scope.hi, "original_format":scope.original_format, "preflight_only":true,
        }));
    };
    Ok(json!({
        "media_type":media_type, "candidate_id":id, "language":super::guarded::decode(*language)?,
        "forced":*forced == 1, "hearing_impaired":*hi == 1, "overwrite":false,
    }))
}

// Bazarr indexes certain regional languages using its own code2/code3 aliases.
fn same_language(candidate: &str, code: &str) -> bool {
    fn alias(language: &str) -> &str {
        match language {
            "pb" | "pob" => "pt-br",
            "pt-pt" | "por" => "pt",
            "zt" | "zht" | "zh-hant" => "zh-tw",
            "ea" | "spl" | "es-419" => "es-mx",
            _ => language,
        }
    }

    alias(&candidate.to_ascii_lowercase()) == alias(&code.to_ascii_lowercase())
}

fn indexed_subtitles(
    entries: &Value,
    target: &Prepared,
    candidate_language: &str,
) -> Result<Vec<(bool, bool)>> {
    let entries = entries
        .as_array()
        .filter(|entries| entries.len() <= 512)
        .ok_or("subtitle index unavailable")?;
    let video = Path::new(
        target.evidence[0]
            .as_str()
            .ok_or("invalid subtitle target path")?,
    );
    let video_stem = video
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or("invalid subtitle target path")?;
    let mut matching = Vec::new();
    for entry in entries {
        let path = match entry.get("path") {
            Some(Value::Null) if entry["embedded_track_id"].as_i64().is_some_and(|id| id > 0) => {
                continue;
            }
            Some(Value::String(path)) if !path.is_empty() && path.len() <= 4096 => path,
            _ => return Err("ambiguous subtitle index"),
        };
        let code2 = language(&entry["code2"]).ok();
        let code3 = language(&entry["code3"]).ok();
        let subtitle = Path::new(path);
        if subtitle.parent() != video.parent() {
            return Err("ambiguous subtitle directory");
        }
        let tags = subtitle
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| stem.strip_prefix(video_stem))
            .and_then(|suffix| suffix.strip_prefix('.'))
            .ok_or("ambiguous subtitle index")?;
        let tagged_language = tags.split('.').next().ok_or("ambiguous subtitle index")?;
        if ![code2, code3]
            .into_iter()
            .flatten()
            .any(|code| same_language(tagged_language, code))
        {
            return Err("ambiguous or untagged subtitle index");
        }
        if [code2, code3]
            .into_iter()
            .flatten()
            .any(|code| same_language(candidate_language, code))
        {
            let forced = entry["forced"]
                .as_bool()
                .ok_or("ambiguous subtitle index")?;
            let hi = entry["hi"].as_bool().ok_or("ambiguous subtitle index")?;
            matching.push((forced, hi));
        }
    }
    Ok(matching)
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    let candidate = engine.candidates.access(spec, false)?;
    let provider = engine.provider("bazarr")?;
    let (target, index) = subtitles::target(candidate.search, provider).await?;
    if candidate.target != target_hash(&target.scope, &target.evidence)? {
        return Err("subtitle target identity changed");
    }
    if !indexed_subtitles(&index, &target, &candidate.language)?.is_empty() {
        return Err("matching external subtitle already indexed");
    }
    let providers = provider.get("/api/providers", &[]).await?;
    if !subtitles::provider_evidence(&providers)?.contains(&(candidate.provider.as_str(), true)) {
        return Err("selected subtitle provider unavailable");
    }
    Ok(Prepared {
        scope: public_scope(&candidate),
        evidence: json!([candidate.handle, candidate.provider, target.scope]),
    })
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
    let Ok(candidate) = engine.candidates.access(spec, true) else {
        return Ok(Outcome::new(State::Stale, "subtitle_candidate_unavailable"));
    };
    if fresh.evidence[0] != candidate.handle || fresh.scope != public_scope(&candidate) {
        return Ok(Outcome::new(State::Stale, "subtitle_candidate_unavailable"));
    }
    let mut body = json!({
        "provider":candidate.provider, "subtitle":candidate.handle, "hi":token(candidate.hi),
        "forced":token(candidate.forced), "original_format":token(candidate.original_format),
    });
    let path = match candidate.search.op {
        Op::SubtitleMovie => {
            body["radarrid"] = json!(spec.target);
            "/api/providers/movies"
        }
        Op::SubtitleEpisode => {
            body["episodeid"] = json!(spec.target);
            body["seriesid"] = fresh.evidence[2][0].clone();
            "/api/providers/episodes"
        }
        _ => return Err("invalid subtitle operation"),
    };
    let response = engine
        .provider("bazarr")?
        .request(Method::POST, path, &[], Some(&body))
        .await?;
    Ok(if response.status() == 204 {
        Outcome::new(State::Accepted, "subtitle_download_accepted")
    } else {
        Outcome::new(State::Unknown, "subtitle_download_unconfirmed")
    })
}

pub(super) async fn verify(spec: Spec, engine: &Engine, record: &Record) -> Result<Outcome> {
    if record.state != State::Accepted {
        return Ok(Outcome::new(
            State::Unknown,
            "subtitle_download_unconfirmed",
        ));
    }
    let (search, _) = selection(spec)?;
    let scope = parse_scope(&record.scope)?;
    let (target, index) = subtitles::target(search, engine.provider("bazarr")?).await?;
    if scope.target == target_hash(&target.scope, &target.evidence)?
        && indexed_subtitles(&index, &target, &scope.language)
            .is_ok_and(|tracks| tracks.contains(&(scope.forced, scope.hi)))
    {
        // The index proves presence, while other jobs could have made the file.
        return Ok(Outcome::new(State::Verified, "matching_subtitle_indexed"));
    }
    Ok(Outcome::new(State::Accepted, "subtitle_download_accepted"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_expires_and_cannot_cross_media_or_be_consumed_twice() {
        let cache = Candidates::default();
        let search = Spec {
            op: Op::SubtitleMovie,
            target: 12,
            param: None,
        };
        let fresh = Prepared {
            scope: vec![1],
            evidence: json!([["video"], []]),
        };
        let row = json!({"provider":"synthetic","subtitle":"opaque","language":"hu",
            "forced":"False","hearing_impaired":"False","original_format":"False"});
        let store = || {
            cache
                .store(search, &fresh, std::slice::from_ref(&row))
                .unwrap()[0]["candidate_id"]
                .as_i64()
                .unwrap()
        };
        let id = store();
        let spec = Spec {
            op: Op::Download,
            target: 12,
            param: Some(id * 2),
        };
        assert!(cache.access(Spec { target: 13, ..spec }, true).is_err());
        assert!(
            cache
                .access(
                    Spec {
                        param: Some(id * 2 + 1),
                        ..spec
                    },
                    true
                )
                .is_err()
        );
        assert!(cache.access(spec, true).is_ok());
        assert!(cache.access(spec, true).is_err());
        let next = store();
        cache
            .0
            .lock()
            .unwrap()
            .entries
            .get_mut(&next)
            .unwrap()
            .expires = Instant::now();
        assert!(
            cache
                .access(
                    Spec {
                        param: Some(next * 2),
                        ..spec
                    },
                    false
                )
                .is_err()
        );
    }
}
