use std::num::{NonZeroU16, NonZeroU32};

use serde_json::{Value, json};

use crate::{
    probe::Registry,
    safe::{label, number},
};

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_response";
const PAGE_SIZE: usize = 10;
const SUBTITLE_LIMIT: usize = 20;

#[derive(Clone, Copy)]
pub enum Kind {
    Movies,
    Episodes,
}

pub async fn wanted(
    registry: &Registry,
    kind: Kind,
    page: NonZeroU16,
    language: Option<&str>,
) -> Result<Value> {
    validate_language(language)?;
    let path = match kind {
        Kind::Movies => "/api/movies/wanted",
        Kind::Episodes => "/api/episodes/wanted",
    };
    let offset = (usize::from(page.get()) - 1) * PAGE_SIZE;
    let response = registry
        .read(
            "bazarr",
            path,
            &[
                ("start", &offset.to_string()),
                ("length", &PAGE_SIZE.to_string()),
            ],
        )
        .await?;
    summarize_wanted(&response, kind, page, language)
}

pub async fn health(registry: &Registry) -> Result<Value> {
    let response = registry.read("bazarr", "/api/system/health", &[]).await?;
    summarize_health(&response)
}

pub async fn item(registry: &Registry, kind: Kind, id: NonZeroU32) -> Result<Value> {
    let (path, key, field) = match kind {
        Kind::Movies => ("/api/movies", "radarrid[]", "radarrId"),
        Kind::Episodes => ("/api/episodes", "episodeid[]", "sonarrEpisodeId"),
    };
    let id_string = id.to_string();
    let mut query = vec![(key, id_string.as_str())];
    if matches!(kind, Kind::Movies) {
        query.push(("length", "10"));
    }
    let response = registry.read("bazarr", path, &query).await?;
    let rows = response["data"].as_array().ok_or(INVALID)?;
    if let Some(total) = response.get("total")
        && number(total) != Some(rows.len() as u64)
    {
        return Err(INVALID);
    }
    let row = match rows.as_slice() {
        [] => return Ok(json!({"found": false})),
        [row] if media_id(&row[field]) == Some(id.get()) => row,
        _ => return Err(INVALID),
    };
    let mut result = json!({
        "found": true,
        "monitored": row["monitored"].as_bool(),
        "title": label(&row["title"]),
    });
    match kind {
        Kind::Movies => {
            result["radarr_id"] = json!(id);
            result["imdb_number"] = json!(crate::safe::imdb_number(&row["imdbId"]));
        }
        Kind::Episodes => {
            result["sonarr_series_id"] = json!(media_id(&row["sonarrSeriesId"]));
            result["sonarr_episode_id"] = json!(id);
            result["season_number"] = json!(number(&row["season"]));
            result["episode_number"] = json!(number(&row["episode"]));
        }
    }
    for (source, key) in [("subtitles", "available"), ("missing_subtitles", "missing")] {
        let rows = row[source].as_array().ok_or(INVALID)?;
        let variants = rows
            .iter()
            .filter_map(variant)
            .take(SUBTITLE_LIMIT)
            .collect::<Vec<_>>();
        result[key] = json!({
            "total": rows.len(), "incomplete": rows.len() != variants.len(), "variants": variants,
        });
    }
    Ok(result)
}

// Two Sonarr instances can assign the same local IDs to unrelated shows.
pub async fn verify_series(registry: &Registry, series_id: u64, tvdb_id: u32) -> Result<()> {
    let response = registry
        .read(
            "bazarr",
            "/api/series",
            &[("seriesid[]", &series_id.to_string()), ("length", "1")],
        )
        .await?;
    let [show] = response["data"].as_array().ok_or(INVALID)?.as_slice() else {
        return Err("unverified");
    };
    if response.get("total").is_some_and(|n| number(n) != Some(1)) {
        return Err("unverified");
    }
    let local = number(&show["sonarrSeriesId"]).ok_or("unverified")?;
    let global = media_id(&show["tvdbId"]).ok_or("unverified")?;
    if local != series_id || global != tvdb_id {
        return Err("identity_conflict");
    }
    Ok(())
}

fn variant(subtitle: &Value) -> Option<Value> {
    Some(json!({
        "code2": language_code(&subtitle["code2"], 2)?,
        "code3": language_code(&subtitle["code3"], 3),
        "forced": subtitle["forced"].as_bool(),
        "hi": subtitle["hi"].as_bool(),
    }))
}

fn validate_language(language: Option<&str>) -> Result<()> {
    if language.is_some_and(|code| !is_language_code(code, 2)) {
        return Err("invalid_language");
    }
    Ok(())
}

fn summarize_health(response: &Value) -> Result<Value> {
    let issues = response["data"].as_array().ok_or(INVALID)?;
    if !issues.iter().all(Value::is_object) {
        return Err(INVALID);
    }
    Ok(json!({"issue_count": issues.len()}))
}

fn summarize_wanted(
    response: &Value,
    kind: Kind,
    page: NonZeroU16,
    language: Option<&str>,
) -> Result<Value> {
    let offset = (u64::from(page.get()) - 1) * PAGE_SIZE as u64;
    let total = number(&response["total"]).ok_or(INVALID)?;
    let rows = response["data"].as_array().ok_or(INVALID)?;
    if !rows.is_empty() && total < offset + rows.len() as u64 {
        return Err(INVALID);
    }
    let mut items = Vec::new();
    for row in rows.iter().take(PAGE_SIZE) {
        if let Some(item) = wanted_item(row, kind, language)? {
            items.push(item);
        }
    }
    Ok(json!({
        "page": page.get(), "total": total, "has_more": total > offset + PAGE_SIZE as u64,
        "language": language, "filter_scope": "page", "scanned": rows.len().min(PAGE_SIZE),
        "matched": items.len(), "items": items,
    }))
}

fn wanted_item(row: &Value, kind: Kind, language: Option<&str>) -> Result<Option<Value>> {
    let subtitles = row["missing_subtitles"].as_array().ok_or(INVALID)?;
    let mut missing = Vec::new();
    let mut matching = 0;
    for subtitle in subtitles {
        let Some(code2) = language_code(&subtitle["code2"], 2) else {
            continue;
        };
        if language.is_some_and(|language| code2 != language) {
            continue;
        }
        matching += 1;
        if missing.len() < SUBTITLE_LIMIT {
            missing.push(variant(subtitle).ok_or(INVALID)?);
        }
    }
    if language.is_some() && matching == 0 {
        return Ok(None);
    }
    let mut item = match kind {
        Kind::Movies => json!({
            "title": label(&row["title"]), "radarr_id": media_id(&row["radarrId"]),
        }),
        Kind::Episodes => {
            let (season_number, episode_number) = episode_numbers(&row["episode_number"]).unzip();
            json!({
                "series_title": label(&row["seriesTitle"]),
                "sonarr_series_id": media_id(&row["sonarrSeriesId"]),
                "sonarr_episode_id": media_id(&row["sonarrEpisodeId"]),
                "season_number": season_number, "episode_number": episode_number,
            })
        }
    };
    item["missing_subtitles_total"] = json!(subtitles.len());
    item["missing_subtitles_truncated"] = json!(matching > SUBTITLE_LIMIT);
    item["missing_subtitles"] = json!(missing);
    Ok(Some(item))
}

fn media_id(value: &Value) -> Option<u32> {
    u32::try_from(number(value)?).ok().filter(|id| *id != 0)
}

fn episode_numbers(value: &Value) -> Option<(u16, u16)> {
    let (season, episode) = value.as_str()?.split_once('x')?;
    let digits = |part: &str| {
        (part.len() <= 5 && part.bytes().all(|digit| digit.is_ascii_digit()))
            .then(|| part.parse::<u16>().ok())
            .flatten()
    };
    Some((digits(season)?, digits(episode)?))
}

fn language_code(value: &Value, length: usize) -> Option<&str> {
    value.as_str().filter(|code| is_language_code(code, length))
}

fn is_language_code(code: &str, length: usize) -> bool {
    // Bazarr also defines its own codes such as `pb` for Brazilian Portuguese.
    code.len() == length && code.bytes().all(|byte| byte.is_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_filter_changes_only_the_current_page() {
        let response = json!({"total":24,"data":[{
            "radarrId":41,"title":"Example Film","sceneName":"private-release",
            "missing_subtitles":[
                {"code2":"hu","code3":"hun","name":"private-name","forced":true,"hi":false},
                {"code2":"en","code3":"eng","forced":false,"hi":true},
            ],
        },{
            "radarrId":42,"title":"Other Film","missing_subtitles":[{"code2":"en","code3":"eng"}],
        }]});
        let page = NonZeroU16::new(2).unwrap();
        let report = summarize_wanted(&response, Kind::Movies, page, Some("hu")).unwrap();
        assert_eq!(report["page"], 2);
        assert_eq!(report["total"], 24);
        assert_eq!(report["has_more"], true);
        assert_eq!(report["filter_scope"], "page");
        assert_eq!(report["language"], "hu");
        assert_eq!(report["scanned"], 2);
        assert_eq!(report["matched"], 1);
        assert_eq!(
            report["items"][0],
            json!({
                "title":"Example Film","radarr_id":41,"missing_subtitles_total":2,
                "missing_subtitles_truncated":false,
                "missing_subtitles":[{"code2":"hu","code3":"hun","forced":true,"hi":false}],
            })
        );
        assert!(!report.to_string().contains("private"));

        let report = summarize_wanted(&response, Kind::Movies, page, Some("de")).unwrap();
        assert_eq!(report["matched"], 0);
        assert_eq!(report["total"], 24);
        assert_eq!(report["has_more"], true);
    }

    #[test]
    fn episode_uses_only_numeric_identifiers_and_series_display_title() {
        let response = json!({"total":2,"data":[{
            "seriesTitle":"Example Series","episodeTitle":"private-episode",
            "episode_number":"0x12","sonarrSeriesId":19,"sonarrEpisodeId":21,
            "missing_subtitles":[{"code2":"pb","code3":"pob","forced":"true","hi":true}],
            "path":"/secret/episode.mkv",
        },{
            "seriesTitle":"/unsafe/title","episode_number":"1x-5",
            "missing_subtitles":[{"code2":"en","code3":"https://secret.test/","hi":false}],
        }]});
        let report = summarize_wanted(&response, Kind::Episodes, NonZeroU16::MIN, None).unwrap();
        let row = &report["items"][0];
        assert_eq!(row["series_title"], "Example Series");
        assert_eq!(row["sonarr_series_id"], 19);
        assert_eq!(row["sonarr_episode_id"], 21);
        assert_eq!(row["season_number"], 0);
        assert_eq!(row["episode_number"], 12);
        assert_eq!(row["missing_subtitles"][0]["code2"], "pb");
        assert!(row["missing_subtitles"][0]["forced"].is_null());
        assert!(report["items"][1]["season_number"].is_null());
        assert!(report["items"][1]["episode_number"].is_null());
        assert!(report["items"][1]["series_title"].is_null());
        assert!(!report.to_string().contains("private-episode"));
        assert!(!report.to_string().contains("secret"));
    }

    #[test]
    fn limits_both_page_rows_and_nested_subtitles_without_hiding_filter_matches() {
        let mut subtitles = vec![json!({"code2":"en"}); SUBTITLE_LIMIT + 1];
        subtitles.push(json!({"code2":"hu","code3":"hun"}));
        let rows = vec![json!({"radarrId":1,"missing_subtitles":subtitles}); PAGE_SIZE + 1];
        let response = json!({"total":rows.len(),"data":rows});
        let page = NonZeroU16::MIN;
        let report = summarize_wanted(&response, Kind::Movies, page, None).unwrap();
        assert_eq!(report["matched"], PAGE_SIZE);
        assert_eq!(report["items"][0]["missing_subtitles_truncated"], true);
        assert_eq!(
            report["items"][0]["missing_subtitles"]
                .as_array()
                .unwrap()
                .len(),
            SUBTITLE_LIMIT
        );

        let report = summarize_wanted(&response, Kind::Movies, page, Some("hu")).unwrap();
        assert_eq!(report["matched"], PAGE_SIZE);
        assert_eq!(report["items"][0]["missing_subtitles_truncated"], false);
        assert_eq!(report["items"][0]["missing_subtitles"][0]["code3"], "hun");
    }

    #[test]
    fn validates_language_and_wanted_shape() {
        assert_eq!(validate_language(Some("hu")), Ok(()));
        assert_eq!(validate_language(None), Ok(()));
        for value in ["HU", "hun", "h1", "ö", "hu ", "en:hi", "../hu", ""] {
            assert_eq!(validate_language(Some(value)), Err("invalid_language"));
        }
        let invalid = json!({"total":1,"data":[{"missing_subtitles":null}]});
        assert_eq!(
            summarize_wanted(&invalid, Kind::Movies, NonZeroU16::MIN, None),
            Err(INVALID)
        );
    }

    #[test]
    fn health_returns_a_count_and_rejects_an_invalid_health_list() {
        assert_eq!(
            summarize_health(&json!({"data":[]})),
            Ok(json!({"issue_count":0}))
        );
        assert_eq!(
            summarize_health(&json!({"data":[{"issue":"/secret/path","object":"secret-object"}]})),
            Ok(json!({"issue_count":1}))
        );
        assert_eq!(summarize_health(&json!({"data":[null]})), Err(INVALID));
    }
}
