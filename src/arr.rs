use std::num::NonZeroU16;

use serde_json::{Value, json};

use crate::{
    probe::Registry,
    safe::{choice, label, number},
};

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_response";
const PAGE_SIZE: usize = 10;

#[derive(Clone, Copy)]
pub enum App {
    Sonarr,
    Radarr,
}

impl App {
    fn service(self) -> &'static str {
        match self {
            Self::Sonarr => "sonarr",
            Self::Radarr => "radarr",
        }
    }
}

#[derive(Clone, Copy)]
pub enum List {
    Missing,
    Queue,
    History,
}

pub async fn page(registry: &Registry, app: App, list: List, page: NonZeroU16) -> Result<Value> {
    let page_number = page.to_string();
    let page_size = PAGE_SIZE.to_string();
    let mut query = vec![
        ("page", page_number.as_str()),
        ("pageSize", page_size.as_str()),
    ];
    let path = match list {
        List::Missing => "/api/v3/wanted/missing",
        List::Queue => "/api/v3/queue",
        List::History => {
            query.extend([("sortKey", "date"), ("sortDirection", "descending")]);
            "/api/v3/history"
        }
    };
    match (app, list) {
        (App::Sonarr, List::Missing) => query.push(("includeSeries", "true")),
        (App::Radarr, List::Missing) => (),
        (_, List::Queue | List::History) => match app {
            App::Sonarr => query.extend([("includeSeries", "true"), ("includeEpisode", "true")]),
            App::Radarr => query.push(("includeMovie", "true")),
        },
    };
    if matches!(list, List::Queue) {
        let include_unknown = match app {
            App::Sonarr => "includeUnknownSeriesItems",
            App::Radarr => "includeUnknownMovieItems",
        };
        query.push((include_unknown, "true"));
    }
    let response = registry.read(app.service(), path, &query).await?;
    summarize_page(&response, app, list, page.get())
}

pub async fn episode(
    registry: &Registry,
    tvdb_id: u32,
    season: u16,
    episode: u16,
) -> Result<Value> {
    if tvdb_id == 0 || tvdb_id > i32::MAX as u32 {
        return Err("invalid_tvdb_id");
    }
    let series_response = registry
        .read(
            "sonarr",
            "/api/v3/series",
            &[("tvdbId", &tvdb_id.to_string())],
        )
        .await?;
    let mut report = json!({
        "found": false, "tvdb_id": tvdb_id, "season_number": season, "episode_number": episode,
    });
    let Some(series) = unique_match(&series_response, |row| id(&row["tvdbId"]) == Some(tvdb_id))?
    else {
        report["reason"] = json!("series_not_found");
        return Ok(report);
    };
    let series_id = id(&series["id"]).ok_or(INVALID)?;
    let response = registry
        .read(
            "sonarr",
            "/api/v3/episode",
            &[
                ("seriesId", &series_id.to_string()),
                ("seasonNumber", &season.to_string()),
            ],
        )
        .await?;
    let Some(item) = find_episode(&response, series_id, season, episode)? else {
        report["series_id"] = json!(series_id);
        report["series_title"] = json!(label(&series["title"]));
        report["series_monitored"] = json!(series["monitored"].as_bool());
        report["reason"] = json!("episode_not_found");
        return Ok(report);
    };
    id(&item["id"]).ok_or(INVALID)?;
    let mut report = sonarr_item(item, item, series, List::Missing);
    report["found"] = json!(true);
    Ok(report)
}

pub async fn movie(registry: &Registry, tmdb_id: u32) -> Result<Value> {
    if tmdb_id == 0 || tmdb_id > i32::MAX as u32 {
        return Err("invalid_tmdb_id");
    }
    let response = registry
        .read(
            "radarr",
            "/api/v3/movie",
            &[("tmdbId", &tmdb_id.to_string())],
        )
        .await?;
    let Some(item) = unique_match(&response, |row| id(&row["tmdbId"]) == Some(tmdb_id))? else {
        return Ok(json!({"found": false, "tmdb_id": tmdb_id, "reason": "movie_not_found"}));
    };
    id(&item["id"]).ok_or(INVALID)?;
    let mut report = radarr_item(item, item, List::Missing);
    report["found"] = json!(true);
    Ok(report)
}

fn find_episode(
    response: &Value,
    series_id: u32,
    season: u16,
    episode: u16,
) -> Result<Option<&Value>> {
    unique_match(response, |row| {
        id(&row["seriesId"]) == Some(series_id)
            && number(&row["seasonNumber"]) == Some(season.into())
            && number(&row["episodeNumber"]) == Some(episode.into())
    })
}

fn unique_match(response: &Value, matches: impl Fn(&Value) -> bool) -> Result<Option<&Value>> {
    let records = response.as_array().ok_or(INVALID)?;
    let mut found = None;
    for row in records {
        if !row.is_object() {
            return Err(INVALID);
        }
        if matches(row) && found.replace(row).is_some() {
            return Err("ambiguous_match");
        }
    }
    Ok(found)
}

fn summarize_page(response: &Value, app: App, list: List, requested: u16) -> Result<Value> {
    let total = number(&response["totalRecords"]).ok_or(INVALID)?;
    let rows = response["records"].as_array().ok_or(INVALID)?;
    let page = u16::try_from(number(&response["page"]).ok_or(INVALID)?).map_err(|_| INVALID)?;
    // Imports can finish between calls. Use the actual earlier queue
    // page instead of assuming a particular server's rounding behavior.
    let clamped = matches!(list, List::Queue) && page < requested;
    if page == 0
        || (page != requested && !clamped)
        || number(&response["pageSize"]) != Some(PAGE_SIZE as u64)
        || (!rows.is_empty()
            && total < u64::from(page - 1) * (PAGE_SIZE as u64) + rows.len() as u64)
    {
        return Err(INVALID);
    }
    let items = rows
        .iter()
        .take(PAGE_SIZE)
        .map(|row| {
            if !row.is_object() {
                return Err(INVALID);
            }
            let mut item = match (app, list) {
                (App::Sonarr, List::Missing) => sonarr_item(row, row, &row["series"], list),
                (App::Sonarr, _) => sonarr_item(row, &row["episode"], &row["series"], list),
                (App::Radarr, List::Missing) => radarr_item(row, row, list),
                (App::Radarr, _) => radarr_item(row, &row["movie"], list),
            };
            match list {
                List::Missing => (),
                List::Queue => add_queue_fields(&mut item, row),
                List::History => add_history_fields(&mut item, row),
            }
            Ok(item)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "requested_page": requested, "page": page, "total": total, "has_more": u64::from(page) * (PAGE_SIZE as u64) < total,
        "items": items,
    }))
}

fn sonarr_item(row: &Value, episode: &Value, series: &Value, list: List) -> Value {
    let monitored = episode["monitored"].as_bool();
    let series_monitored = series["monitored"].as_bool();
    let has_file = episode["hasFile"].as_bool();
    let effective_monitored = match (monitored, series_monitored) {
        (Some(false), _) | (_, Some(false)) => Some(false),
        _ => monitored,
    };
    json!({
        "episode_file_id": id(&episode["episodeFileId"]),
        "episode_id": id(&episode["id"]).or_else(|| id(&row["episodeId"])),
        "series_id": id(&series["id"]).or_else(|| id(&row["seriesId"])),
        "tvdb_id": id(&series["tvdbId"]),
        "series_title": label(&series["title"]),
        "episode_title": label(&episode["title"]),
        "season_number": number(&episode["seasonNumber"]),
        "episode_number": number(&episode["episodeNumber"]),
        "air_date_utc": utc_date(&episode["airDateUtc"]),
        "monitored": monitored,
        "series_monitored": series_monitored,
        "has_file": has_file,
        "quality_profile_id": id(&series["qualityProfileId"]),
        "quality": quality(&row["quality"]).or_else(|| quality(&episode["episodeFile"]["quality"])),
        "reason": matches!(list, List::Missing)
            .then(|| file_reason(has_file, effective_monitored, None)).flatten(),
    })
}

fn radarr_item(row: &Value, movie: &Value, list: List) -> Value {
    const RELEASE_STATES: &[&str] = &["deleted", "tba", "announced", "inCinemas", "released"];
    let monitored = movie["monitored"].as_bool();
    let has_file = movie["hasFile"].as_bool();
    let is_available = movie["isAvailable"].as_bool();
    json!({
        "movie_file_id": id(&movie["movieFileId"]).or_else(|| id(&movie["movieFile"]["id"])),
        "movie_id": id(&movie["id"]).or_else(|| id(&row["movieId"])),
        "tmdb_id": id(&movie["tmdbId"]),
        "title": label(&movie["title"]),
        "year": number(&movie["year"]),
        "monitored": monitored,
        "has_file": has_file,
        "is_available": is_available,
        "minimum_availability": choice(&movie["minimumAvailability"], RELEASE_STATES),
        "release_status": choice(&movie["status"], RELEASE_STATES),
        "quality_profile_id": id(&movie["qualityProfileId"]),
        "quality": quality(&row["quality"]).or_else(|| quality(&movie["movieFile"]["quality"])),
        "reason": matches!(list, List::Missing)
            .then(|| file_reason(has_file, monitored, is_available)).flatten(),
    })
}

fn file_reason(
    has_file: Option<bool>,
    monitored: Option<bool>,
    available: Option<bool>,
) -> Option<&'static str> {
    match (has_file, monitored, available) {
        (Some(true), _, _) => Some("has_file"),
        (_, Some(false), _) => Some("unmonitored"),
        (_, _, Some(false)) => Some("not_available"),
        (Some(false), _, _) => Some("missing"),
        _ => None,
    }
}

fn add_queue_fields(item: &mut Value, row: &Value) {
    const STATUSES: &[&str] = &[
        "unknown",
        "queued",
        "paused",
        "downloading",
        "completed",
        "failed",
        "warning",
        "delay",
        "downloadClientUnavailable",
        "fallback",
    ];
    const STATES: &[&str] = &[
        "downloading",
        "importBlocked",
        "importPending",
        "importing",
        "imported",
        "failedPending",
        "failed",
        "ignored",
    ];
    let status = choice(&row["status"], STATUSES);
    let tracked_status = choice(&row["trackedDownloadStatus"], &["ok", "warning", "error"]);
    let state = choice(&row["trackedDownloadState"], STATES);
    let reason = match (state, status, tracked_status) {
        (Some("failedPending" | "failed"), _, _) | (_, Some("failed"), _) => {
            Some("download_failed")
        }
        (Some("importBlocked"), _, _) => Some("import_blocked"),
        (Some("importPending" | "importing"), _, Some("error")) => Some("import_failed"),
        (Some("importPending"), _, Some("warning")) => Some("import_warning"),
        (Some("importPending"), _, _) => Some("awaiting_import"),
        (Some("importing"), _, _) => Some("importing"),
        (Some("imported"), _, _) => Some("imported"),
        (_, Some("downloadClientUnavailable"), _) => Some("download_client_unavailable"),
        (_, Some("queued" | "delay"), _) => Some("waiting"),
        (_, Some("downloading"), _) => Some("downloading"),
        (_, Some("paused"), _) => Some("paused"),
        (_, Some("completed"), _) => Some("download_completed"),
        _ => None,
    };
    item["queue_id"] = json!(id(&row["id"]));
    item["status"] = json!(status);
    item["tracked_download_status"] = json!(tracked_status);
    item["tracked_download_state"] = json!(state);
    item["reason"] = json!(reason);
    item["size_bytes"] = json!(size(&row["size"]));
    item["size_left_bytes"] = json!(size(&row["sizeLeft"]).or_else(|| size(&row["sizeleft"])));
}

fn add_history_fields(item: &mut Value, row: &Value) {
    const EVENTS: &[&str] = &[
        "unknown",
        "grabbed",
        "seriesFolderImported",
        "downloadFolderImported",
        "downloadFailed",
        "episodeFileDeleted",
        "episodeFileRenamed",
        "movieFolderImported",
        "movieFileImported",
        "movieFileDeleted",
        "movieFileRenamed",
        "downloadIgnored",
    ];
    item["history_id"] = json!(id(&row["id"]));
    item["event_type"] = json!(choice(&row["eventType"], EVENTS));
    item["date"] = json!(utc_date(&row["date"]));
    item["quality_cutoff_not_met"] = json!(row["qualityCutoffNotMet"].as_bool());
}

fn id(value: &Value) -> Option<u32> {
    u32::try_from(number(value)?).ok().filter(|id| *id != 0)
}

fn size(value: &Value) -> Option<serde_json::Number> {
    number(value).map(Into::into).or_else(|| {
        let value = value.as_f64().filter(|value| *value >= 0.0)?;
        serde_json::Number::from_f64(value)
    })
}

fn quality(value: &Value) -> Option<Value> {
    let quality = &value["quality"];
    let id = number(&quality["id"]);
    let name = label(&quality["name"]);
    (id.is_some() || name.is_some()).then(|| json!({"id": id, "name": name}))
}

fn utc_date(value: &Value) -> Option<&str> {
    let raw = value.as_str()?;
    let utc = raw
        .strip_suffix('Z')
        .or_else(|| raw.strip_suffix("+00:00"))?;
    let (date, time) = utc.split_once('T')?;
    let (time, fraction) = time.split_once('.').unwrap_or((time, "0"));
    if fraction.is_empty() || fraction.len() > 9 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let date_valid = date_parts(date, '-', &[(4, 1, 9999), (2, 1, 12), (2, 1, 31)]);
    let time_valid = date_parts(time, ':', &[(2, 0, 23), (2, 0, 59), (2, 0, 59)]);
    (date_valid && time_valid).then_some(raw)
}

fn date_parts(value: &str, delimiter: char, ranges: &[(usize, u16, u16); 3]) -> bool {
    let mut parts = value.split(delimiter);
    ranges.iter().all(|&(length, min, max)| {
        parts.next().is_some_and(|part| {
            part.len() == length
                && part.bytes().all(|b| b.is_ascii_digit())
                && part
                    .parse::<u16>()
                    .is_ok_and(|number| (min..=max).contains(&number))
        })
    }) && parts.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episode_requires_the_exact_series_season_and_episode_including_specials() {
        let candidate = json!({"id":9,"seriesId":42,"seasonNumber":0,"episodeNumber":2});
        let response = json!([
            {"id":8,"seriesId":43,"seasonNumber":0,"episodeNumber":2},
            {"id":7,"seriesId":42,"seasonNumber":1,"episodeNumber":2},
            {"id":6,"seriesId":42,"seasonNumber":0,"episodeNumber":3},
            candidate
        ]);
        assert_eq!(find_episode(&response, 42, 0, 2), Ok(Some(&candidate)));
        assert_eq!(find_episode(&response, 42, 0, 1), Ok(None));
        assert_eq!(
            find_episode(&json!([candidate, candidate]), 42, 0, 2),
            Err("ambiguous_match")
        );
        assert_eq!(find_episode(&json!({"records":[]}), 42, 0, 2), Err(INVALID));
        assert_eq!(find_episode(&json!([null]), 42, 0, 2), Err(INVALID));
    }

    #[test]
    fn bounds_pages_and_checks_the_pagination_contract() {
        let response = json!({
            "page": 2, "pageSize": PAGE_SIZE, "totalRecords": 31,
            "records": vec![json!({"title":"Synthetic Film"}); PAGE_SIZE + 1],
        });
        let report = summarize_page(&response, App::Radarr, List::Missing, 2).unwrap();
        assert_eq!(report["page"], 2);
        assert_eq!(report["total"], 31);
        assert_eq!(report["has_more"], true);
        assert_eq!(report["items"].as_array().unwrap().len(), PAGE_SIZE);
        assert_eq!(
            summarize_page(&response, App::Radarr, List::Missing, 1),
            Err(INVALID)
        );
        let empty = json!({"page": 3, "pageSize": PAGE_SIZE, "totalRecords": 21, "records": []});
        let report = summarize_page(&empty, App::Sonarr, List::Queue, 3).unwrap();
        assert_eq!(report["has_more"], false);
    }

    #[test]
    fn a_drained_queue_can_reset_the_page() {
        let response = json!({"page":1,"pageSize":10,"totalRecords":0,"records":[]});
        let report = summarize_page(&response, App::Sonarr, List::Queue, 2).unwrap();
        assert_eq!(report["page"], 1);
        assert_eq!(report["requested_page"], 2);
        assert_eq!(report["has_more"], false);
        assert_eq!(
            summarize_page(&response, App::Radarr, List::History, 2),
            Err(INVALID)
        );
    }

    #[test]
    fn accepts_an_earlier_queue_page_with_a_partial_last_page() {
        let response = json!({"page":1,"pageSize":10,"totalRecords":11,"records":[{"id":42}]});
        let report = summarize_page(&response, App::Radarr, List::Queue, 3).unwrap();
        assert_eq!(report["page"], 1);
        assert_eq!(report["requested_page"], 3);
        assert_eq!(report["has_more"], true);
        let invalid = json!({"page":2,"pageSize":10,"totalRecords":11,"records":[{},{}]});
        assert_eq!(
            summarize_page(&invalid, App::Radarr, List::Queue, 3),
            Err(INVALID)
        );
    }

    #[test]
    fn queue_reasons_follow_whitelisted_status_fields() {
        let response = json!({"page":1,"pageSize":10,"totalRecords":2,"records":[{
            "id":7, "seriesId":42, "episodeId":9,
            "series":{"id":42, "title":"Synthetic Series", "tvdbId":100, "path":"/secret/series"},
            "episode":{"id":9,"seasonNumber":0,"episodeNumber":2,"title":"Bonus"},
            "title":"PRIVATE-RELEASE-NAME","downloadId":"secret-download-id",
            "outputPath":"/secret/path","statusMessages":[{"messages":["secret-status"]}],
            "errorMessage":"secret-error", "status":"completed",
            "trackedDownloadStatus":"warning", "trackedDownloadState":"importPending",
            "size":6400, "sizeleft":0.0, "quality":{"quality":{"id":14,"name":"WEBRip-1080p"}},
        }, {
            "status":"https://secret.test/queue", "trackedDownloadState":"secret-state",
        }]});
        let report = summarize_page(&response, App::Sonarr, List::Queue, 1).unwrap();
        let item = &report["items"][0];
        assert_eq!(item["reason"], "import_warning");
        assert_eq!(item["status"], "completed");
        assert_eq!(item["episode_title"], "Bonus");
        assert_eq!(item["size_left_bytes"].as_f64(), Some(0.0));
        assert_eq!(item["quality"]["name"], "WEBRip-1080p");
        assert!(report["items"][1]["reason"].is_null());
        for value in ["PRIVATE-RELEASE-NAME", "secret-", "/secret/", "secret.test"] {
            assert!(!report.to_string().contains(value));
        }
    }

    #[test]
    fn distinguishes_no_file_availability_and_monitoring() {
        let mut movie = json!({
            "id":9,"tmdbId":22,"hasFile":false,"monitored":true,"isAvailable":false,
            "minimumAvailability":"released","status":"inCinemas",
        });
        assert_eq!(
            radarr_item(&movie, &movie, List::Missing)["reason"],
            "not_available"
        );
        movie["isAvailable"] = json!(true);
        assert_eq!(
            radarr_item(&movie, &movie, List::Missing)["reason"],
            "missing"
        );
        movie["monitored"] = json!(false);
        assert_eq!(
            radarr_item(&movie, &movie, List::Missing)["reason"],
            "unmonitored"
        );
        movie["hasFile"] = json!(true);
        assert_eq!(
            radarr_item(&movie, &movie, List::Missing)["reason"],
            "has_file"
        );

        let episode = json!({"monitored":true,"hasFile":false,"airDateUtc":"2026-03-26T14:00:00Z"});
        let series = json!({"monitored":false});
        let report = sonarr_item(&episode, &episode, &series, List::Missing);
        assert_eq!(report["reason"], "unmonitored");
        assert_eq!(report["monitored"], true);
        assert_eq!(report["series_monitored"], false);
        assert_eq!(report["air_date_utc"], "2026-03-26T14:00:00Z");
    }

    #[test]
    fn history_timestamps_and_event_types_allow_only_known_shapes() {
        let response = json!({"page":1,"pageSize":10,"totalRecords":2,"records":[{
            "id":5, "movieId":7, "eventType":"downloadFolderImported",
            "date":"2026-03-26T14:00:00.1234567Z", "qualityCutoffNotMet":false,
            "sourceTitle":"secret-release", "data":{"private":"secret-path"},
        },{
            "date":"2026-03-26T14:00:00.1 secretZ", "eventType":"secret-event",
        }]});
        let report = summarize_page(&response, App::Radarr, List::History, 1).unwrap();
        let item = &report["items"][0];
        assert_eq!(item["movie_id"], 7);
        assert_eq!(item["event_type"], "downloadFolderImported");
        assert_eq!(item["date"], "2026-03-26T14:00:00.1234567Z");
        assert_eq!(item["quality_cutoff_not_met"], false);
        assert!(report["items"][1]["date"].is_null());
        assert!(report["items"][1]["event_type"].is_null());
        assert!(!report.to_string().contains("secret"));
    }
}
