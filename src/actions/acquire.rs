use std::{collections::BTreeSet, path::Path};

use jiff::Timestamp;
use reqwest::Method;
use serde_json::{Value, json};

use super::{
    Result, Spec,
    client::Provider,
    engine::Engine,
    journal::{Record, State},
    operation::{Op, Outcome, Prepared},
};

const COMMAND: &str = "/api/v3/command";
const MAX_SEASON_EPISODES: usize = 100;

fn number(value: &Value, key: &str, minimum: i64) -> Result<i64> {
    value[key]
        .as_i64()
        .filter(|n| (minimum..=i32::MAX as i64).contains(n))
        .ok_or("missing numeric evidence")
}

fn rows(value: &Value) -> Result<&[Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or("invalid provider rows")
}

fn flag(value: &Value, key: &str) -> Result<bool> {
    value[key].as_bool().ok_or("invalid provider flag")
}

async fn item(provider: &Provider, route: &str, id: i64) -> Result<Value> {
    let value = provider.get(&format!("{route}/{id}"), &[]).await?;
    if number(&value, "id", 1)? != id {
        return Err("target identity mismatch");
    }
    Ok(value)
}

fn file_present(value: &Value, key: &str) -> Result<bool> {
    let has_file = flag(value, "hasFile")?;
    if has_file != (number(value, key, 0)? > 0) {
        return Err("inconsistent file evidence");
    }
    Ok(has_file)
}

fn eligible_episode(value: &Value) -> Result<Timestamp> {
    if !flag(value, "monitored")? || file_present(value, "episodeFileId")? {
        return Err("episode is not eligible");
    }
    value["airDateUtc"]
        .as_str()
        .and_then(|date| date.parse::<Timestamp>().ok())
        .filter(|date| *date <= Timestamp::now())
        .ok_or("episode air date is unconfirmed or future")
}

fn season_number(spec: Spec) -> Result<i64> {
    spec.param
        .filter(|n| (0..=i32::MAX as i64).contains(n))
        .ok_or("invalid season")
}

async fn season_items(provider: &Provider, series: i64, season: i64) -> Result<Vec<Value>> {
    let result = provider
        .get(
            "/api/v3/episode",
            &[
                ("seriesId", series.to_string()),
                ("seasonNumber", season.to_string()),
            ],
        )
        .await?;
    let mut episodes = rows(&result)?.to_vec();
    if episodes.is_empty() || episodes.len() > MAX_SEASON_EPISODES {
        return Err("season is empty or exceeds action limit");
    }
    let mut ids = BTreeSet::new();
    let mut episode_numbers = BTreeSet::new();
    let mut external_ids = BTreeSet::new();
    for episode in &episodes {
        if number(episode, "seasonNumber", 0)? != season
            || number(episode, "seriesId", 1)? != series
            || !ids.insert(number(episode, "id", 1)?)
            || !episode_numbers.insert(number(episode, "episodeNumber", 1)?)
            || !external_ids.insert(number(episode, "tvdbId", 1)?)
        {
            return Err("ambiguous season episode roster");
        }
    }
    episodes.sort_unstable_by_key(|episode| episode["id"].as_i64());
    Ok(episodes)
}

async fn season_queue(provider: &Provider, series: i64, season: i64) -> Result<bool> {
    let result = provider
        .get(
            "/api/v3/queue/details",
            &[
                ("seriesId", series.to_string()),
                ("includeEpisode", "true".into()),
            ],
        )
        .await?;
    let mut conflict = false;
    for row in rows(&result)? {
        if number(row, "seriesId", 1)? != series {
            return Err("inconsistent series queue evidence");
        }
        let row_season = number(row, "seasonNumber", 0)?;
        let episode = number(row, "episodeId", 1)?;
        if !row["episode"].is_null()
            && (number(&row["episode"], "id", 1)? != episode
                || number(&row["episode"], "seriesId", 1)? != series
                || number(&row["episode"], "seasonNumber", 0)? != row_season)
        {
            return Err("inconsistent episode queue evidence");
        }
        conflict |= row_season == season;
    }
    Ok(conflict)
}

async fn movie_queue(provider: &Provider, movie_id: i64) -> Result<bool> {
    let result = provider
        .get(
            "/api/v3/queue/details",
            &[("movieId", movie_id.to_string())],
        )
        .await?;
    let queue = rows(&result)?;
    for row in queue {
        if number(row, "movieId", 1)? != movie_id {
            return Err("inconsistent movie queue evidence");
        }
    }
    Ok(!queue.is_empty())
}

async fn monitored_series(provider: &Provider, series_id: i64) -> Result<Value> {
    let series = item(provider, "/api/v3/series", series_id).await?;
    if !flag(&series, "monitored")? {
        return Err("series is unmonitored");
    }
    Ok(series)
}

fn episode_identity(episode: &Value, series: &Value) -> Result<Vec<i64>> {
    Ok(vec![
        number(episode, "seriesId", 1)?,
        number(series, "tvdbId", 1)?,
        number(episode, "seasonNumber", 0)?,
        number(episode, "episodeNumber", 1)?,
        number(episode, "tvdbId", 1)?,
    ])
}

async fn prepare_search(spec: Spec, provider: &Provider) -> Result<Prepared> {
    let (scope, evidence, conflict) = match spec.op {
        Op::EpisodeSearch => {
            let episode = item(provider, "/api/v3/episode", spec.target).await?;
            let aired = eligible_episode(&episode)?;
            let series_id = number(&episode, "seriesId", 1)?;
            let series = monitored_series(provider, series_id).await?;
            let scope = episode_identity(&episode, &series)?;
            let conflict = season_queue(provider, series_id, scope[2]).await?;
            (
                scope,
                json!([aired.as_second(), aired.subsec_nanosecond()]),
                conflict,
            )
        }
        Op::SeasonSearch => {
            let season = season_number(spec)?;
            let series = monitored_series(provider, spec.target).await?;
            let mut matching_seasons = 0;
            for row in rows(&series["seasons"])? {
                if number(row, "seasonNumber", 0)? == season {
                    if !flag(row, "monitored")? {
                        return Err("season is unmonitored");
                    }
                    matching_seasons += 1;
                }
            }
            if matching_seasons != 1 {
                return Err("missing or ambiguous monitored season");
            }
            let episodes = season_items(provider, spec.target, season).await?;
            let mut scope = vec![number(&series, "tvdbId", 1)?, season];
            let mut identities = Vec::with_capacity(episodes.len());
            for episode in &episodes {
                let aired = eligible_episode(episode)?;
                scope.push(number(episode, "id", 1)?);
                identities.push(json!([
                    number(episode, "episodeNumber", 1)?,
                    number(episode, "tvdbId", 1)?,
                    aired.as_second(),
                    aired.subsec_nanosecond()
                ]));
            }
            let conflict = season_queue(provider, spec.target, season).await?;
            (scope, json!(identities), conflict)
        }
        Op::MovieSearch => {
            let movie = item(provider, "/api/v3/movie", spec.target).await?;
            if !flag(&movie, "monitored")?
                || file_present(&movie, "movieFileId")?
                || !flag(&movie, "isAvailable")?
                || movie["status"].as_str() != Some("released")
            {
                return Err("movie is not eligible");
            }
            let scope = vec![number(&movie, "tmdbId", 1)?];
            (
                scope,
                Value::Null,
                movie_queue(provider, spec.target).await?,
            )
        }
        _ => return Err("invalid search operation"),
    };
    if conflict {
        return Err("target has conflicting queue entries");
    }
    Ok(Prepared { scope, evidence })
}

fn search_command(spec: Spec) -> Result<Value> {
    match spec.op {
        Op::EpisodeSearch => Ok(json!({"name":"EpisodeSearch","episodeIds":[spec.target]})),
        Op::SeasonSearch => Ok(
            json!({"name":"SeasonSearch","seriesId":spec.target,"seasonNumber":season_number(spec)?}),
        ),
        Op::MovieSearch => Ok(json!({"name":"MoviesSearch","movieIds":[spec.target]})),
        _ => Err("invalid search operation"),
    }
}

fn search_job(response: &Value, request: &Value) -> Result<i64> {
    let id = number(response, "id", 1)?;
    let fields = request.as_object().ok_or("invalid search command")?;
    if response["name"] != request["name"]
        || fields
            .iter()
            .any(|(key, value)| key != "name" && response["body"][key] != *value)
    {
        return Err("search command identity mismatch");
    }
    Ok(id)
}

fn with_job(state: State, job: i64, note: &'static str) -> Outcome {
    Outcome {
        delivery: None,
        state,
        job: Some(job),
        job_started_at: None,
        note,
    }
}

async fn submit_search(spec: Spec, provider: &Provider) -> Result<Outcome> {
    let payload = search_command(spec)?;
    let (status, response) = provider
        .send(Method::POST, COMMAND, &[], Some(&payload))
        .await?;
    if status != 201 {
        return Err("search submission unconfirmed");
    }
    let job = search_job(&response, &payload)?;
    Ok(match response["status"].as_str() {
        Some("started") => with_job(State::Running, job, "search_running"),
        _ => with_job(State::Accepted, job, "search_accepted"),
    })
}

async fn observe_search(spec: Spec, provider: &Provider, scope: &[i64]) -> Result<&'static str> {
    let (files_observed, queue_observed) = match (spec.op, scope) {
        (Op::EpisodeSearch, [series_id, _, season, _, _]) => {
            let episode = item(provider, "/api/v3/episode", spec.target).await?;
            let series = item(provider, "/api/v3/series", *series_id).await?;
            if episode_identity(&episode, &series)? != scope {
                return Err("search target identity changed");
            }
            let files = file_present(&episode, "episodeFileId")?;
            let result = provider
                .get(
                    "/api/v3/queue/details",
                    &[("episodeIds", spec.target.to_string())],
                )
                .await?;
            let queue = rows(&result)?;
            for row in queue {
                if number(row, "episodeId", 1)? != spec.target
                    || number(row, "seriesId", 1)? != *series_id
                    || number(row, "seasonNumber", 0)? != *season
                {
                    return Err("inconsistent episode queue evidence");
                }
            }
            (files, !queue.is_empty())
        }
        (Op::SeasonSearch, [series_tvdb, season, ids @ ..]) => {
            let series = item(provider, "/api/v3/series", spec.target).await?;
            let episodes = season_items(provider, spec.target, *season).await?;
            let current_ids = episodes
                .iter()
                .map(|episode| number(episode, "id", 1))
                .collect::<Result<Vec<_>>>()?;
            if number(&series, "tvdbId", 1)? != *series_tvdb || current_ids != ids {
                return Err("search target identity changed");
            }
            let files = episodes
                .iter()
                .map(|episode| file_present(episode, "episodeFileId"))
                .collect::<Result<Vec<_>>>()?
                .contains(&true);
            (files, season_queue(provider, spec.target, *season).await?)
        }
        (Op::MovieSearch, [tmdb]) => {
            let movie = item(provider, "/api/v3/movie", spec.target).await?;
            if number(&movie, "tmdbId", 1)? != *tmdb {
                return Err("search target identity changed");
            }
            (
                file_present(&movie, "movieFileId")?,
                movie_queue(provider, spec.target).await?,
            )
        }
        _ => return Err("invalid search approval scope"),
    };
    Ok(match (files_observed, queue_observed) {
        (true, true) => "search_completed_file_and_queue_observed",
        (true, false) => "search_completed_file_observed",
        (false, true) => "search_completed_queue_observed",
        (false, false) => "search_completed_no_acquisition_observed",
    })
}

async fn verify_search(
    spec: Spec,
    provider: &Provider,
    record: &Record,
    job: i64,
) -> Result<Outcome> {
    let request = search_command(spec)?;
    let response = provider
        .get(&format!("{COMMAND}/{job}"), &[])
        .await
        .map_err(|_| "search status unavailable, check the journal and poll again")?;
    if search_job(&response, &request).ok() != Some(job) {
        return Ok(with_job(State::Unknown, job, "search_job_unconfirmed"));
    }
    let (state, note) = match (response["status"].as_str(), response["result"].as_str()) {
        (Some("queued"), _) if record.state != State::Running => {
            (State::Accepted, "search_accepted")
        }
        (Some("started"), _) => (State::Running, "search_running"),
        (Some("completed"), Some("successful")) => (
            State::Verified,
            observe_search(spec, provider, &record.scope)
                .await
                .unwrap_or("search_completed_acquisition_unconfirmed"),
        ),
        (Some("completed"), Some("unsuccessful"))
        | (Some("failed" | "aborted" | "cancelled" | "orphaned"), _) => {
            (State::Failed, "search_failed")
        }
        _ => (State::Unknown, "search_result_unconfirmed"),
    };
    Ok(with_job(state, job, note))
}

fn add_resource(op: Op) -> Result<(&'static str, &'static str)> {
    match op {
        Op::SeriesAdd => Ok(("/api/v3/series", "tvdbId")),
        Op::MovieAdd => Ok(("/api/v3/movie", "tmdbId")),
        _ => Err("invalid add operation"),
    }
}

fn trusted_path(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|path| {
            path.len() <= 4096
                && path.starts_with('/')
                && path.len() > 1
                && path[1..]
                    .split('/')
                    .all(|part| !matches!(part, "" | "." | ".."))
                && !path
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\\' | ':'))
        })
        .ok_or("invalid provider library path")
}

async fn configured_root(provider: &Provider, root_id: i64) -> Result<String> {
    let root = item(provider, "/api/v3/rootfolder", root_id).await?;
    if !flag(&root, "accessible")?
        || root["freeSpace"].as_u64().is_none_or(|free| free == 0)
        || !rows(&root["unmappedFolders"])?.is_empty()
    {
        return Err("require accessible storage with free space and no unmapped folders");
    }
    Ok(trusted_path(&root["path"])?.to_owned())
}

async fn canonical(spec: Spec, provider: &Provider) -> Result<Value> {
    let result = match spec.op {
        Op::SeriesAdd => {
            let result = provider
                .get(
                    "/api/v3/series/lookup",
                    &[("term", format!("tvdb:{}", spec.target))],
                )
                .await?;
            let [series] = rows(&result)? else {
                return Err("series lookup is ambiguous");
            };
            if series["seriesType"] != "standard" {
                return Err("only a confirmed standard series can be added");
            }
            series.clone()
        }
        Op::MovieAdd => {
            provider
                .get(
                    "/api/v3/movie/lookup/tmdb",
                    &[("tmdbId", spec.target.to_string())],
                )
                .await?
        }
        _ => return Err("invalid add operation"),
    };
    let (_, external) = add_resource(spec.op)?;
    if number(&result, external, 1)? != spec.target {
        return Err("canonical provider identity mismatch");
    }
    if result["title"].as_str().is_none_or(|title| {
        title.trim().is_empty() || title.len() > 1024 || title.chars().any(char::is_control)
    }) {
        return Err("canonical title is missing");
    }
    Ok(result)
}

// A new title has no internal ID. Include unassociated downloads and
// require enough identity evidence to exclude every returned queue entry.
async fn check_add_queue(spec: Spec, provider: &Provider) -> Result<()> {
    let (unknown, include, media, id, external) = match spec.op {
        Op::SeriesAdd => (
            "includeUnknownSeriesItems",
            "includeSeries",
            "series",
            "seriesId",
            "tvdbId",
        ),
        Op::MovieAdd => (
            "includeUnknownMovieItems",
            "includeMovie",
            "movie",
            "movieId",
            "tmdbId",
        ),
        _ => return Err("invalid add operation"),
    };
    let page = provider
        .get(
            "/api/v3/queue",
            &[
                ("page", "1".into()),
                ("pageSize", "100".into()),
                (unknown, "true".into()),
                (include, "true".into()),
            ],
        )
        .await?;
    let records = rows(&page["records"])?;
    if records.len() > 100 || number(&page, "totalRecords", 0)? != records.len() as i64 {
        return Err("incomplete acquisition queue evidence");
    }
    for row in records {
        if number(row, id, 1)? != number(&row[media], "id", 1)?
            || number(&row[media], external, 1)? == spec.target
        {
            return Err("existing or ambiguous acquisition");
        }
    }
    Ok(())
}

async fn prepare_add(spec: Spec, provider: &Provider) -> Result<Prepared> {
    let (route, external) = add_resource(spec.op)?;
    let existing = provider
        .get(route, &[(external, spec.target.to_string())])
        .await?;
    if !rows(&existing)?.is_empty() {
        return Err("target already exists or could not be disambiguated");
    }
    let context = add_context(spec, provider).await?;
    check_add_queue(spec, provider).await?;
    Ok(context)
}

async fn add_context(spec: Spec, provider: &Provider) -> Result<Prepared> {
    let lookup = canonical(spec, provider).await?;
    let (profile_id, root_id) = provider.defaults()?;
    let profile = item(provider, "/api/v3/qualityprofile", profile_id).await?;
    let root = configured_root(provider, root_id).await?;
    Ok(Prepared {
        scope: vec![profile_id, root_id],
        evidence: json!({"title":lookup["title"],"year":lookup["year"],"root":root,"profile":profile}),
    })
}

async fn submit_add(spec: Spec, provider: &Provider, fresh: Prepared) -> Result<Outcome> {
    let (route, external) = add_resource(spec.op)?;
    let [profile_id, _] = fresh.scope[..] else {
        return Err("invalid add scope");
    };
    let root = trusted_path(&fresh.evidence["root"])?;
    let title = fresh.evidence["title"]
        .as_str()
        .ok_or("missing canonical title")?;
    let payload = match spec.op {
        Op::SeriesAdd => json!({
            "tvdbId":spec.target,"title":title,"qualityProfileId":profile_id,"rootFolderPath":root,
            "seriesType":"standard","seasonFolder":true,"monitored":true,"monitorNewItems":"all",
            "tags":[],"addOptions":{"monitor":"all","searchForMissingEpisodes":false,"searchForCutoffUnmetEpisodes":false}
        }),
        Op::MovieAdd => json!({
            "tmdbId":spec.target,"qualityProfileId":profile_id,"rootFolderPath":root,
            "minimumAvailability":"released","monitored":true,"tags":[],
            "addOptions":{"monitor":"movieOnly","searchForMovie":false}
        }),
        _ => return Err("invalid add operation"),
    };
    let (status, response) = provider
        .send(Method::POST, route, &[], Some(&payload))
        .await?;
    if status != 201 || number(&response, external, 1)? != spec.target {
        return Err("add submission unconfirmed");
    }
    Ok(with_job(
        State::Accepted,
        number(&response, "id", 1)?,
        "add_accepted",
    ))
}

async fn check_added(
    spec: Spec,
    provider: &Provider,
    engine: &Engine,
    record: &Record,
    job: i64,
) -> Result<()> {
    let scope = record.scope.as_slice();
    let (route, external) = add_resource(spec.op)?;
    let [profile_id, _] = scope else {
        return Err("invalid add scope");
    };
    let current = add_context(spec, provider).await?;
    engine.check_binding(record, &current)?;
    let result = provider
        .get(route, &[(external, spec.target.to_string())])
        .await?;
    let [observed] = rows(&result)? else {
        return Err("added target is ambiguous");
    };
    let root = trusted_path(&current.evidence["root"])?;
    let path = trusted_path(&observed["path"])?;
    let settings = match spec.op {
        Op::SeriesAdd => {
            observed["seriesType"] == "standard"
                && observed["monitorNewItems"] == "all"
                && flag(observed, "seasonFolder")?
        }
        Op::MovieAdd => observed["minimumAvailability"] == "released",
        _ => return Err("invalid add operation"),
    };
    if number(observed, "id", 1)? != job
        || number(observed, external, 1)? != spec.target
        || number(observed, "qualityProfileId", 1)? != *profile_id
        || observed["rootFolderPath"].as_str() != Some(root)
        || !flag(observed, "monitored")?
        || !settings
        || !Path::new(path)
            .strip_prefix(root)
            .is_ok_and(|relative| !relative.as_os_str().is_empty())
    {
        return Err("added target could not be confirmed");
    }
    Ok(())
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    let provider = engine.provider(spec.op.provider())?;
    match spec.op {
        Op::SeriesAdd | Op::MovieAdd => prepare_add(spec, provider).await,
        _ => prepare_search(spec, provider).await,
    }
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
    let provider = engine.provider(spec.op.provider())?;
    match spec.op {
        Op::SeriesAdd | Op::MovieAdd => submit_add(spec, provider, fresh).await,
        _ => submit_search(spec, provider).await,
    }
}

pub(super) async fn verify(spec: Spec, engine: &Engine, record: &Record) -> Result<Outcome> {
    let provider = engine.provider(spec.op.provider())?;
    let Some(job) = record.job else {
        return Ok(Outcome::new(State::Unknown, "submission_unconfirmed"));
    };
    match spec.op {
        Op::SeriesAdd | Op::MovieAdd => Ok(
            if check_added(spec, provider, engine, record, job)
                .await
                .is_ok()
            {
                with_job(State::Verified, job, "add_observed")
            } else {
                with_job(record.state, job, "add_accepted")
            },
        ),
        _ => verify_search(spec, provider, record, job).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_job_requires_exact_provider_scope() {
        for (op, param) in [
            (Op::EpisodeSearch, None),
            (Op::SeasonSearch, Some(3)),
            (Op::MovieSearch, None),
        ] {
            let request = search_command(Spec {
                op,
                target: 22,
                param,
            })
            .unwrap();
            let response = json!({"id":4,"name":request["name"],"body":request});
            assert_eq!(search_job(&response, &request), Ok(4));

            let other = search_command(Spec {
                op,
                target: 11,
                param,
            })
            .unwrap();
            assert!(search_job(&response, &other).is_err());
            assert!(
                search_job(&json!({"id":4,"name":request["name"],"body":{}}), &request).is_err()
            );
        }
    }

    #[test]
    fn root_path_rejects_traversal_and_urls() {
        assert!(trusted_path(&json!("/media/tv")).is_ok());
        for path in [
            "/media/../tv",
            "/media//tv",
            "/",
            "https://example.com/tv",
            "media/tv",
            "/media/./tv",
            "/t\nv",
        ] {
            assert!(trusted_path(&json!(path)).is_err());
        }
    }
}
