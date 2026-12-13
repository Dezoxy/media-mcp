//! Correlate bounded, read-only evidence. A failed join never authorizes
//! matching by a weaker identifier or exposing another title's records.
use std::{
    num::{NonZeroU16, NonZeroU32},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::time::timeout;

use crate::{
    Flodni,
    arr::{self, App, List},
    imports, monitoring, playback,
    probe::Registry,
    requests,
    safe::number,
    subtitles,
};

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_response";
const FIRST: NonZeroU16 = NonZeroU16::MIN;
const BUDGET: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub enum Target {
    Movie {
        tmdb_id: u32,
    },
    Episode {
        tvdb_id: u32,
        season: u16,
        episode: u16,
    },
}

impl Target {
    fn app(self) -> App {
        match self {
            Self::Movie { .. } => App::Radarr,
            Self::Episode { .. } => App::Sonarr,
        }
    }

    fn media_type(self) -> &'static str {
        match self {
            Self::Movie { .. } => "movie",
            Self::Episode { .. } => "episode",
        }
    }

    fn external_id(self) -> u32 {
        match self {
            Self::Movie { tmdb_id } => tmdb_id,
            Self::Episode { tvdb_id, .. } => tvdb_id,
        }
    }

    fn local_key(self) -> &'static str {
        match self {
            Self::Movie { .. } => "movie_id",
            Self::Episode { .. } => "episode_id",
        }
    }

    fn requested(self, row: &Value) -> bool {
        match self {
            Self::Movie { tmdb_id } => row["media_type"] == "movie" && row["tmdb_id"] == tmdb_id,
            Self::Episode {
                tvdb_id, season, ..
            } => {
                row["media_type"] == "tv"
                    && row["tvdb_id"] == tvdb_id
                    && row["seasons"]
                        .as_array()
                        .is_some_and(|seasons| seasons.iter().any(|s| s["season_number"] == season))
            }
        }
    }

    async fn lookup(self, registry: &Registry) -> Result<Value> {
        match self {
            Self::Movie { tmdb_id } => arr::movie(registry, tmdb_id).await,
            Self::Episode {
                tvdb_id,
                season,
                episode,
            } => arr::episode(registry, tvdb_id, season, episode).await,
        }
    }
}

fn section(result: Result<Value>) -> Value {
    match result {
        Ok(data) => json!({"status":"ok","data":data}),
        Err("ambiguous_match") => json!({"status":"ambiguous"}),
        Err(
            status @ ("disabled" | "unverified" | "not_applicable" | "not_in_sample"
            | "identity_conflict"),
        ) => json!({"status":status}),
        Err(_) => json!({"status":"unavailable"}),
    }
}

fn subset(page: &Value, key: &str, matches: impl Fn(&Value) -> bool) -> Result<Value> {
    let rows = page[key].as_array().ok_or(INVALID)?;
    let total = number(&page["total"]).ok_or(INVALID)?;
    let matching = rows.iter().filter(|row| matches(row)).collect::<Vec<_>>();
    let items = matching.iter().take(3).collect::<Vec<_>>();
    Ok(json!({
        "scanned":rows.len(),"total":total,"more_in_source":total > rows.len() as u64,
        "matched":matching.len(),"truncated":matching.len()>items.len(),"items":items,
    }))
}

pub async fn diagnose(
    registry: &Registry,
    upstream: Option<&Flodni>,
    target: Target,
) -> Result<Value> {
    if !(1..=i32::MAX as u32).contains(&target.external_id()) {
        return Err("invalid_id");
    }
    let metrics = async {
        if !registry.enabled("prometheus") {
            return Err("disabled");
        }
        monitoring::media_health(registry).await
    };
    let season = match target {
        Target::Movie { .. } => None,
        Target::Episode { season, .. } => Some(season),
    };
    let (library, requested, metrics) = tokio::join!(
        timeout(BUDGET, target.lookup(registry)),
        requests::seerr_requests(registry, FIRST, false, season),
        metrics,
    );
    let mut report = json!({
        "library":section(library.unwrap_or(Err("timeout"))),
        "requests":section(requested.and_then(|page| subset(&page,"items",|row| target.requested(row)))),
        "service_metrics":section(metrics),
    });

    let mut item = report["library"]["data"].clone();
    // Never use a reflected credential as a Plex search term.
    registry.redact_credentials(&mut item);
    let local_id = number(&item[target.local_key()])
        .and_then(|id| u32::try_from(id).ok())
        .and_then(NonZeroU32::new);
    if let Some(local_id) = local_id.filter(|_| item["found"] == true) {
        let queue = arr::page(registry, target.app(), List::Queue, FIRST);
        let (queued, subs, import, playback) = tokio::join!(
            queue,
            timeout(
                BUDGET,
                verified_subtitles(registry, target, local_id, &item)
            ),
            imported(registry, upstream, target, local_id.get(), &item),
            playback_evidence(registry, target, &item),
        );
        report["queue"] = section(queued.and_then(|page| {
            subset(&page, "items", |row| {
                row[target.local_key()] == local_id.get()
            })
        }));
        report["subtitles"] = section(subs.unwrap_or(Err("timeout")));
        (report["import"], report["flodni_sessions"]) = import;
        (
            report["plex"],
            report["plex_sessions"],
            report["tautulli_history"],
        ) = playback;
    } else {
        for key in [
            "queue",
            "subtitles",
            "import",
            "flodni_sessions",
            "plex",
            "plex_sessions",
            "tautulli_history",
        ] {
            report[key] = section(Err("not_applicable"));
        }
    }
    let partial = report.as_object().ok_or(INVALID)?.values().any(|row| {
        !matches!(
            row["status"].as_str(),
            Some("ok" | "disabled" | "not_applicable")
        ) || row["data"]["partial"] == true
            || row["data"]["status"] == "ambiguous"
    });
    report["partial"] = json!(partial);
    report["kind"] = json!(target.media_type());
    Ok(report)
}

async fn verified_subtitles(
    registry: &Registry,
    target: Target,
    local_id: NonZeroU32,
    library: &Value,
) -> Result<Value> {
    let kind = match target {
        Target::Movie { .. } => subtitles::Kind::Movies,
        Target::Episode { .. } => subtitles::Kind::Episodes,
    };
    let data = subtitles::item(registry, kind, local_id).await?;
    if data["found"] == false {
        return Ok(data);
    }
    let compare = |a: &str, b: &str| match (number(&library[a]), number(&data[b])) {
        (Some(left), Some(right)) if left == right => Ok(()),
        (Some(_), Some(_)) => Err("identity_conflict"),
        _ => Err("unverified"),
    };
    match target {
        Target::Movie { .. } => compare("imdb_number", "imdb_number")?,
        Target::Episode { tvdb_id, .. } => {
            compare("series_id", "sonarr_series_id")?;
            compare("season_number", "season_number")?;
            compare("episode_number", "episode_number")?;
            let series_id = number(&library["series_id"]).ok_or("unverified")?;
            subtitles::verify_series(registry, series_id, tvdb_id).await?;
        }
    }
    Ok(data)
}

async fn imported(
    registry: &Registry,
    upstream: Option<&Flodni>,
    target: Target,
    local_id: u32,
    item: &Value,
) -> (Value, Value) {
    let file_key = match target {
        Target::Movie { .. } => "movie_file_id",
        Target::Episode { .. } => "episode_file_id",
    };
    let file_id = number(&item[file_key])
        .and_then(|id| u32::try_from(id).ok())
        .filter(|id| *id > 0);
    let Some(file_id) = file_id.filter(|_| item["has_file"] == true) else {
        let status = if item["has_file"] == false {
            "not_applicable"
        } else {
            "unverified"
        };
        return (section(Err(status)), section(Err(status)));
    };
    let import = match imports::current(registry, target.app(), local_id, file_id).await {
        Ok(import) => import,
        Err(error) => return (section(Err(error)), section(Err("not_applicable"))),
    };
    let sessions = match upstream {
        Some(flodni) => flodni.for_import(&import).await,
        None => Err("disabled"),
    };
    (section(Ok(import.report())), section(sessions))
}

async fn playback_evidence(
    registry: &Registry,
    target: Target,
    item: &Value,
) -> (Value, Value, Value) {
    let identity = timeout(BUDGET, plex_match(registry, target, item))
        .await
        .unwrap_or(Err("timeout"));
    let Ok(candidate) = identity else {
        let status = if registry.enabled("plex") {
            "not_applicable"
        } else {
            "disabled"
        };
        return (
            section(identity.map(|row| row.fields)),
            section(Err(status)),
            section(Err(status)),
        );
    };
    let key = &candidate.fields["rating_key"];
    let (sessions, history) = tokio::join!(
        playback::plex_sessions(registry),
        timeout(BUDGET, playback::verified_history(registry, &candidate)),
    );
    let same = |row: &Value| &row["rating_key"] == key && row["media_type"] == target.media_type();
    (
        section(Ok(candidate.fields.clone())),
        section(sessions.and_then(|data| subset(&data, "sessions", same))),
        section(
            history
                .unwrap_or(Err("timeout"))
                .and_then(|data| subset(&data, "history", same)),
        ),
    )
}

async fn plex_match(
    registry: &Registry,
    target: Target,
    item: &Value,
) -> Result<playback::Candidate> {
    if !registry.enabled("plex") {
        return Err("disabled");
    }
    let (kind, title) = match target {
        Target::Movie { .. } => (playback::Kind::Movie, "title"),
        Target::Episode { .. } => (playback::Kind::Show, "series_title"),
    };
    let title = item[title].as_str().ok_or("unverified")?;
    let row = playback::candidate(registry, kind, title, target.external_id()).await?;
    let key = number(&row.fields["rating_key"])
        .filter(|k| *k > 0)
        .ok_or(INVALID)?;
    let Target::Episode {
        season, episode, ..
    } = target
    else {
        return Ok(row);
    };
    let expected = number(&item["episode_tvdb_id"])
        .filter(|n| *n > 0)
        .ok_or("unverified")?;
    playback::episode_by_number(registry, key, season, episode, expected).await
}
