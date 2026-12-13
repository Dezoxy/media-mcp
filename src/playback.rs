use rmcp::schemars;
use serde_json::{Value, json};
use std::num::NonZeroU16;

use crate::{
    probe::Registry,
    safe::{choice, label, number},
};

type Result<T> = std::result::Result<T, &'static str>;

const INVALID: &str = "invalid_response";
const SESSION_LIMIT: usize = 20;
const HISTORY_LIMIT: usize = 10;
const VERSION_LIMIT: usize = 10;
const MEDIA_TYPES: &[&str] = &[
    "movie",
    "show",
    "season",
    "episode",
    "artist",
    "album",
    "track",
    "clip",
    "live",
    "collection",
    "playlist",
    "photo",
    "photoalbum",
];
const STATES: &[&str] = &["playing", "paused", "buffering", "stopped"];
const LOCATIONS: &[&str] = &["lan", "wan", "cellular"];
const VIDEO_CODECS: &[&str] = &[
    "av1",
    "h263",
    "h264",
    "hevc",
    "mjpeg",
    "mpeg1video",
    "mpeg2video",
    "mpeg4",
    "vc1",
    "vp8",
    "vp9",
    "wmv3",
];
const AUDIO_CODECS: &[&str] = &[
    "aac",
    "ac3",
    "alac",
    "dca",
    "dts",
    "dts-hd",
    "eac3",
    "flac",
    "mp2",
    "mp3",
    "opus",
    "pcm",
    "pcm_s16le",
    "pcm_s24le",
    "truehd",
    "vorbis",
    "wmapro",
    "wmav2",
];
const CONTAINERS: &[&str] = &[
    "aac", "avi", "flac", "m4a", "matroska", "mkv", "mov", "mp3", "mp4", "mpeg", "mpegts", "ogg",
    "ts", "wav", "webm", "wmv",
];

#[derive(Clone, Copy, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Movie,
    Show,
}

pub async fn plex_search(
    registry: &Registry,
    kind: Kind,
    title: &str,
    page: NonZeroU16,
) -> Result<Value> {
    let result = search(registry, kind, title, page).await?;
    let items = result
        .items
        .into_iter()
        .map(|item| item.fields)
        .collect::<Vec<_>>();
    Ok(json!({"page":page,"total":result.total,"has_more":result.more,"items":items}))
}

// Keep Plex's internal identifier separate from all serializable fields.
pub struct Candidate {
    pub fields: Value,
    guid: Option<String>,
}

impl Candidate {
    fn new(row: &Value) -> Self {
        Self {
            fields: plex_item_fields(row),
            guid: row["guid"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .map(str::to_owned),
        }
    }
}

struct SearchPage {
    total: Option<u64>,
    more: Option<bool>,
    items: Vec<Candidate>,
}

pub async fn candidate(
    registry: &Registry,
    kind: Kind,
    title: &str,
    external: u32,
) -> Result<Candidate> {
    let field = match kind {
        Kind::Movie => "tmdb_id",
        Kind::Show => "tvdb_id",
    };
    let page = search(registry, kind, title, NonZeroU16::MIN).await?;
    let mut matched = page
        .items
        .into_iter()
        .filter(|row| row.fields[field] == external);
    let first = matched.next().ok_or("not_in_sample")?;
    if matched.next().is_some() {
        return Err("ambiguous_match");
    }
    Ok(first)
}

async fn search(
    registry: &Registry,
    kind: Kind,
    title: &str,
    page: NonZeroU16,
) -> Result<SearchPage> {
    let (code, expected) = match kind {
        Kind::Movie => ("1", "movie"),
        Kind::Show => ("2", "show"),
    };
    if title.chars().count() > 120 || label(&json!(title)).is_none() {
        return Err("invalid title");
    }
    let start = u64::from(page.get() - 1) * 10;
    let response = registry
        .read(
            "plex",
            "/library/all",
            &[
                ("type", code),
                ("title", title.trim()),
                ("X-Plex-Container-Start", &start.to_string()),
                ("X-Plex-Container-Size", "10"),
                ("includeGuids", "1"),
            ],
        )
        .await?;
    let container = &response["MediaContainer"];
    let rows = plex_metadata(&response)?;
    let total = container
        .get("totalSize")
        .map(|v| number(v).ok_or(INVALID))
        .transpose()?;
    let end = start + rows.len() as u64;
    if rows.len() > 10
        || container
            .get("offset")
            .is_some_and(|v| number(v) != Some(start))
        || (start > 0 && !rows.is_empty() && container.get("offset").is_none())
        || rows.iter().any(|row| {
            row["type"] != expected || number(&row["ratingKey"]).is_none_or(|key| key == 0)
        })
        || (!rows.is_empty() && total.is_some_and(|n| n < end))
    {
        return Err(INVALID);
    }
    // Plex may omit pagination metadata for small or empty responses.
    let total = total.or_else(|| (start == 0 && rows.is_empty()).then_some(end));
    let more = total
        .map(|n| end < n)
        .or_else(|| rows.is_empty().then_some(false));
    Ok(SearchPage {
        total,
        more,
        items: rows.iter().map(Candidate::new).collect(),
    })
}

fn external_id(item: &Value, scheme: &str) -> Option<u32> {
    let mut ids = item["Guid"].as_array()?.iter().filter_map(|guid| {
        guid["id"]
            .as_str()?
            .strip_prefix(scheme)?
            .parse()
            .ok()
            .filter(|id| *id != 0)
    });
    let first = ids.next()?;
    ids.all(|id| id == first).then_some(first)
}

/// Plex episode numbering can differ from Sonarr, even for an exact show.
/// Only corroborate playback when both the parent key and episode GUID agree.
pub async fn episode_by_number(
    registry: &Registry,
    show_key: u64,
    season: u16,
    episode: u16,
    expected_tvdb_id: u64,
) -> Result<Candidate> {
    let response = registry
        .read(
            "plex",
            "/library/all",
            &[
                ("type", "4"),
                ("show.id", &show_key.to_string()),
                ("season.index", &season.to_string()),
                ("episode.index", &episode.to_string()),
                ("X-Plex-Container-Start", "0"),
                ("X-Plex-Container-Size", "10"),
                ("includeGuids", "1"),
            ],
        )
        .await?;
    let container = &response["MediaContainer"];
    let rows = plex_metadata(&response)?;
    if container
        .get("offset")
        .is_some_and(|v| number(v) != Some(0))
    {
        return Err(INVALID);
    }
    if container
        .get("totalSize")
        .is_some_and(|v| number(v) != Some(rows.len() as u64))
    {
        return Err("unverified");
    }
    let candidate = match rows {
        [] => return Err("not_in_sample"),
        [row] => Candidate::new(row),
        _ => return Err("ambiguous_match"),
    };
    let item = &candidate.fields;
    if item["media_type"] != "episode"
        || item["grandparent_rating_key"] != show_key
        || item["season_number"] != season
        || item["episode_number"] != episode
        || !number(&item["rating_key"]).is_some_and(|key| key > 0)
    {
        return Err("unverified");
    }
    match number(&item["tvdb_id"]) {
        Some(id) if id == expected_tvdb_id => Ok(candidate),
        Some(_) => Err("identity_conflict"),
        None => Err("unverified"),
    }
}

pub async fn plex_sessions(registry: &Registry) -> Result<Value> {
    let response = registry.read("plex", "/status/sessions", &[]).await?;
    summarize_plex_sessions(&response)
}

pub async fn tautulli_activity(registry: &Registry) -> Result<Value> {
    let response = registry
        .read("tautulli", "/api/v2", &[("cmd", "get_activity")])
        .await?;
    summarize_tautulli_activity(&response)
}

pub async fn tautulli_history(registry: &Registry) -> Result<Value> {
    summarize_tautulli_history(&history_response(registry).await?)
}

async fn history_response(registry: &Registry) -> Result<Value> {
    let length = HISTORY_LIMIT.to_string();
    registry
        .read(
            "tautulli",
            "/api/v2",
            &[("cmd", "get_history"), ("length", &length)],
        )
        .await
}

// Plex rating keys are local to one server. Never attribute a viewer from
// a different server's history to a Plex item with the same numeric key.
pub async fn verified_history(registry: &Registry, item: &Candidate) -> Result<Value> {
    if !registry.enabled("tautulli") {
        return Err("disabled");
    }
    let guid = item.guid.as_deref().ok_or("unverified")?;
    let (plex, tautulli) = tokio::try_join!(
        registry.read("plex", "/", &[]),
        registry.read("tautulli", "/api/v2", &[("cmd", "get_server_identity")]),
    )?;
    let connected = tautulli_data(&tautulli)?;
    let plex_id = machine_id(&plex["MediaContainer"]["machineIdentifier"])?;
    let monitored_id = machine_id(&connected["machine_identifier"])?;
    if plex_id != monitored_id {
        return Err("identity_conflict");
    }
    // History can predate a server migration. A reused key must not join
    // records whose private Plex item GUID disagrees.
    let response = history_response(registry).await?;
    let rows = tautulli_data(&response)?["data"]
        .as_array()
        .ok_or(INVALID)?;
    for row in rows.iter().take(HISTORY_LIMIT) {
        if number(&row["rating_key"]) == number(&item.fields["rating_key"])
            && row["media_type"] == item.fields["media_type"]
        {
            match row["guid"].as_str() {
                None | Some("") => return Err("unverified"),
                Some(id) if id != guid => return Err("identity_conflict"),
                _ => (),
            }
        }
    }
    summarize_tautulli_history(&response)
}

fn machine_id(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| {
            (12..=128).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
        .ok_or("unverified")
}

pub async fn plex_item(registry: &Registry, rating_key: u32) -> Result<Value> {
    if rating_key == 0 {
        return Err("invalid_rating_key");
    }
    let path = format!("/library/metadata/{rating_key}");
    let response = registry.read("plex", &path, &[]).await?;
    summarize_plex_item(&response, rating_key)
}

fn plex_metadata(response: &Value) -> Result<&[Value]> {
    let container = &response["MediaContainer"];
    let size = number(&container["size"]).ok_or(INVALID)?;
    match container.get("Metadata") {
        None if size == 0 => Ok(&[]),
        Some(metadata) => metadata
            .as_array()
            .filter(|rows| rows.len() as u64 == size)
            .map(Vec::as_slice)
            .ok_or(INVALID),
        None => Err(INVALID),
    }
}

fn tautulli_data(response: &Value) -> Result<&Value> {
    let envelope = &response["response"];
    match envelope["result"].as_str() {
        Some("success") if envelope["data"].is_object() => Ok(&envelope["data"]),
        Some("error") => Err("upstream_error"),
        _ => Err(INVALID),
    }
}

fn summarize_plex_sessions(response: &Value) -> Result<Value> {
    let rows = plex_metadata(response)?;
    let sessions = bounded_rows(rows, SESSION_LIMIT, plex_session)?;
    Ok(json!({
        "total": rows.len(), "truncated": rows.len() > sessions.len(), "sessions": sessions,
    }))
}

fn summarize_tautulli_activity(response: &Value) -> Result<Value> {
    let data = tautulli_data(response)?;
    let rows = data["sessions"].as_array().ok_or(INVALID)?;
    let total = number(&data["stream_count"]).ok_or(INVALID)?;
    // Tautulli can filter background audio out of the visible sessions.
    if total < rows.len() as u64 {
        return Err(INVALID);
    }
    let sessions = bounded_rows(rows, SESSION_LIMIT, tautulli_session)?;
    Ok(json!({
        "total": total,
        "visible": rows.len(),
        "truncated": rows.len() > sessions.len(),
        "direct_play": number(&data["stream_count_direct_play"]),
        "direct_stream": number(&data["stream_count_direct_stream"]),
        "transcode": number(&data["stream_count_transcode"]),
        "total_bandwidth_kbps": number(&data["total_bandwidth"]),
        "lan_bandwidth_kbps": number(&data["lan_bandwidth"]),
        "wan_bandwidth_kbps": number(&data["wan_bandwidth"]),
        "sessions": sessions,
    }))
}

fn summarize_tautulli_history(response: &Value) -> Result<Value> {
    let data = tautulli_data(response)?;
    let rows = data["data"].as_array().ok_or(INVALID)?;
    let total = number(&data["recordsFiltered"]).ok_or(INVALID)?;
    if total < rows.len() as u64 {
        return Err(INVALID);
    }
    let history = bounded_rows(rows, HISTORY_LIMIT, tautulli_history_row)?;
    Ok(json!({
        "total": total, "truncated": total > history.len() as u64, "history": history,
    }))
}

fn bounded_rows(
    rows: &[Value],
    limit: usize,
    summarize: fn(&Value) -> Value,
) -> Result<Vec<Value>> {
    rows.iter()
        .take(limit)
        .map(|row| row.is_object().then(|| summarize(row)).ok_or(INVALID))
        .collect()
}

fn plex_item_fields(item: &Value) -> Value {
    json!({
        "rating_key": number(&item["ratingKey"]),
        "tmdb_id": external_id(item,"tmdb://"),
        "tvdb_id": external_id(item,"tvdb://"),
        "parent_rating_key": number(&item["parentRatingKey"]),
        "grandparent_rating_key": number(&item["grandparentRatingKey"]),
        "media_type": choice(&item["type"], MEDIA_TYPES),
        "title": label(&item["title"]),
        "show_title": label(&item["grandparentTitle"]),
        "season_number": episode_number(&item["type"], &item["parentIndex"]),
        "episode_number": episode_number(&item["type"], &item["index"]),
        "duration_ms": number(&item["duration"]),
        "year": number(&item["year"]),
    })
}

fn summarize_plex_item(response: &Value, rating_key: u32) -> Result<Value> {
    let [item] = plex_metadata(response)? else {
        return Err(INVALID);
    };
    if number(&item["ratingKey"]) != Some(rating_key.into()) {
        return Err(INVALID);
    }
    let versions = match item.get("Media") {
        None => &[][..],
        Some(media) => media.as_array().ok_or(INVALID)?.as_slice(),
    };
    let mut result = plex_item_fields(item);
    result["truncated"] = json!(versions.len() > VERSION_LIMIT);
    result["versions"] = json!(bounded_rows(versions, VERSION_LIMIT, plex_media_version)?);
    Ok(result)
}

fn plex_media_version(version: &Value) -> Value {
    json!({
        "media_id": number(&version["id"]),
        "duration_ms": number(&version["duration"]),
        "container": choice(&version["container"], CONTAINERS),
        "video_codec": choice(&version["videoCodec"], VIDEO_CODECS),
        "audio_codec": choice(&version["audioCodec"], AUDIO_CODECS),
        "audio_channels": number(&version["audioChannels"]),
        "bitrate_kbps": number(&version["bitrate"]),
        "width": number(&version["width"]),
        "height": number(&version["height"]),
    })
}

fn plex_session(row: &Value) -> Value {
    let player = &row["Player"];
    let session = &row["Session"];
    let transcode = &row["TranscodeSession"];
    let media = selected(&row["Media"]);
    let part = selected(&media["Part"]);
    let video = stream_decision(&transcode["videoDecision"])
        .or_else(|| plex_stream_decision(part, 1))
        .or_else(|| stream_decision(&media["videoDecision"]));
    let audio = stream_decision(&transcode["audioDecision"])
        .or_else(|| plex_stream_decision(part, 2))
        .or_else(|| stream_decision(&media["audioDecision"]));
    let subtitle = stream_decision(&transcode["subtitleDecision"])
        .or_else(|| plex_stream_decision(part, 3))
        .or_else(|| stream_decision(&media["subtitleDecision"]));

    let mut result = plex_item_fields(row);
    // sessionKey is a transient numeric selector. Session.id stays private.
    if let Some(key) = number(&row["sessionKey"]).filter(|n| (1..=i32::MAX as u64).contains(n)) {
        result["session_key"] = json!(key);
    }
    result["viewer"] = json!(label(&row["User"]["title"]));
    result["state"] = json!(choice(&player["state"], STATES));
    result["position_ms"] = json!(number(&row["viewOffset"]));
    result["bandwidth_kbps"] = json!(number(&session["bandwidth"]));
    result["location"] = json!(choice(&session["location"], LOCATIONS));
    result["relayed"] = json!(flag(&player["relayed"]));
    let container = playback_decision(&part["decision"]);
    result["container_decision"] = json!(container);
    result["decision"] = json!(plex_playback_decision(container, video, audio, subtitle));
    result["video_decision"] = json!(video);
    result["audio_decision"] = json!(audio);
    result["subtitle_decision"] = json!(subtitle);
    result["stream"] = if media.is_object() {
        plex_media_version(media)
    } else {
        Value::Null
    };
    result["stream_video_codec"] = json!(choice(&transcode["videoCodec"], VIDEO_CODECS));
    result["stream_audio_codec"] = json!(choice(&transcode["audioCodec"], AUDIO_CODECS));
    result["transcode_speed"] = json!(speed(&transcode["speed"]));
    result["transcode_throttled"] = json!(flag(&transcode["throttled"]));
    result
}

// Some sessions list more than one media version or part. Use the one Plex
// marked selected, or the only entry for the usual single-version case.
fn selected(value: &Value) -> &Value {
    static MISSING: Value = Value::Null;
    match value.as_array().map(Vec::as_slice) {
        Some([only]) => only,
        Some(choices) => choices
            .iter()
            .find(|item| flag(&item["selected"]) == Some(true))
            .unwrap_or(&MISSING),
        None => &MISSING,
    }
}

fn plex_stream_decision(part: &Value, stream_type: u64) -> Option<&'static str> {
    let streams = part["Stream"].as_array()?;
    let mut matching = streams
        .iter()
        .filter(|stream| number(&stream["streamType"]) == Some(stream_type))
        .peekable();
    let first = matching.next()?;
    let selected = match flag(&first["selected"]) {
        Some(true) => first,
        None if matching.peek().is_none() => first,
        _ => matching.find(|stream| flag(&stream["selected"]) == Some(true))?,
    };
    stream_decision(&selected["decision"])
}

fn plex_playback_decision(
    container: Option<&'static str>,
    video: Option<&str>,
    audio: Option<&str>,
    subtitle: Option<&str>,
) -> Option<&'static str> {
    let streams = [video, audio];
    if streams.contains(&Some("transcode")) || subtitle == Some("burn") {
        Some("transcode")
    } else if streams.contains(&Some("copy")) {
        Some("direct_stream")
    } else {
        // Plex can transcode the container while copying all media tracks.
        container.filter(|decision| *decision != "transcode")
    }
}

fn tautulli_item_fields(row: &Value) -> Value {
    json!({
        "rating_key": number(&row["rating_key"]),
        "parent_rating_key": number(&row["parent_rating_key"]),
        "grandparent_rating_key": number(&row["grandparent_rating_key"]),
        "media_type": choice(&row["media_type"], MEDIA_TYPES),
        "title": label(&row["title"]),
        "show_title": label(&row["grandparent_title"]),
        "season_number": episode_number(&row["media_type"], &row["parent_media_index"]),
        "episode_number": episode_number(&row["media_type"], &row["media_index"]),
        "viewer": label(&row["friendly_name"]),
        "decision": playback_decision(&row["transcode_decision"]),
        "location": choice(&row["location"], LOCATIONS),
        "relayed": flag(&row["relayed"]),
    })
}

fn tautulli_session(row: &Value) -> Value {
    let mut result = tautulli_item_fields(row);
    result["state"] = json!(choice(&row["state"], STATES));
    result["position_ms"] = json!(number(&row["view_offset"]));
    result["duration_ms"] = json!(number(&row["duration"]));
    result["bandwidth_kbps"] = json!(number(&row["bandwidth"]));
    result["video_decision"] = json!(
        stream_decision(&row["stream_video_decision"])
            .or_else(|| stream_decision(&row["video_decision"]))
    );
    result["audio_decision"] = json!(
        stream_decision(&row["stream_audio_decision"])
            .or_else(|| stream_decision(&row["audio_decision"]))
    );
    result["subtitle_decision"] = json!(
        stream_decision(&row["stream_subtitle_decision"])
            .or_else(|| stream_decision(&row["subtitle_decision"]))
    );
    result["source"] = json!({
        "container": choice(&row["container"], CONTAINERS),
        "video_codec": choice(&row["video_codec"], VIDEO_CODECS),
        "audio_codec": choice(&row["audio_codec"], AUDIO_CODECS),
        "bitrate_kbps": number(&row["bitrate"]),
    });
    result["stream_video_codec"] = json!(choice(&row["stream_video_codec"], VIDEO_CODECS));
    result["stream_audio_codec"] = json!(choice(&row["stream_audio_codec"], AUDIO_CODECS));
    result["stream_bitrate_kbps"] = json!(number(&row["stream_bitrate"]));
    result["transcode_speed"] = json!(speed(&row["transcode_speed"]));
    result["transcode_throttled"] = json!(flag(&row["transcode_throttled"]));
    result
}

fn tautulli_history_row(row: &Value) -> Value {
    let mut result = tautulli_item_fields(row);
    result["state"] = json!(choice(&row["state"], STATES));
    result["started_at"] = json!(number(&row["started"]));
    result["stopped_at"] = json!(number(&row["stopped"]));
    result["play_duration_seconds"] = json!(number(&row["play_duration"]));
    result["paused_seconds"] = json!(number(&row["paused_counter"]));
    result["percent_complete"] = json!(number(&row["percent_complete"]).filter(|p| *p <= 100));
    result
}

fn episode_number(media_type: &Value, value: &Value) -> Option<u64> {
    (media_type == "episode").then(|| number(value)).flatten()
}

fn stream_decision(value: &Value) -> Option<&'static str> {
    match value.as_str()? {
        "directplay" | "direct play" => Some("direct_play"),
        "copy" => Some("copy"),
        "transcode" => Some("transcode"),
        "burn" => Some("burn"),
        _ => None,
    }
}

fn playback_decision(value: &Value) -> Option<&'static str> {
    match value.as_str()? {
        "directplay" | "direct play" => Some("direct_play"),
        "directstream" | "direct stream" | "copy" => Some("direct_stream"),
        "transcode" => Some("transcode"),
        _ => None,
    }
}

fn flag(value: &Value) -> Option<bool> {
    value.as_bool().or_else(|| match number(value)? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    })
}

fn speed(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|speed| speed.is_finite() && *speed >= 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plex_sessions_report_direct_play_and_skip_private_fields() {
        let response = json!({"MediaContainer":{"size":1,"Metadata":[{
            "sessionKey":"17", "ratingKey":"41", "type":"episode", "title":"Pilot", "grandparentTitle":"Example Show",
            "parentIndex":1, "index":2, "viewOffset":1200, "duration":240000,
            "Player":{"state":"paused", "relayed":true, "address":"192.0.2.1"},
            "User":{"title":"Alex", "thumb":"https://example.test/avatar"},
            "Session":{"id":"private-session-id", "bandwidth":400, "location":"wan"},
            "Media":[{"id":"7", "Part":[{"decision":"directplay", "file":"/private/test.mkv"}]}]
        }]}});
        let report = summarize_plex_sessions(&response).unwrap();
        let row = &report["sessions"][0];
        assert_eq!(row["rating_key"], 41);
        assert_eq!(row["session_key"], 17);
        assert_eq!(row["show_title"], "Example Show");
        assert_eq!(row["season_number"], 1);
        assert_eq!(row["episode_number"], 2);
        assert_eq!(row["decision"], "direct_play");
        assert_eq!(row["state"], "paused");
        assert_eq!(row["viewer"], "Alex");
        assert_eq!(row["position_ms"], 1200);
        assert_eq!(row["duration_ms"], 240000);
        assert_eq!(row["bandwidth_kbps"], 400);
        for value in [
            "192.0.2.1",
            "private-session-id",
            "/private/test.mkv",
            "example.test",
        ] {
            assert!(!report.to_string().contains(value));
        }
    }

    #[test]
    fn plex_distinguishes_container_conversion_from_track_conversion() {
        let mut row = json!({
            "Player": {"state":"buffering"},
            "Media": [
                {"id":1,"Part":[{"decision":"directplay"}]},
                {"id":2,"selected":true,"Part":[{"decision":"transcode","Stream":[
                    {"streamType":1,"decision":"copy"},
                    {"streamType":2,"decision":"copy","selected":true},
                    {"streamType":2,"decision":"transcode","selected":false}
                ]}]}
            ],
            "TranscodeSession":{"speed":0.72,"throttled":false}
        });
        let report = plex_session(&row);
        assert_eq!(report["state"], "buffering");
        assert_eq!(report["stream"]["media_id"], 2);
        assert_eq!(report["container_decision"], "transcode");
        assert_eq!(report["decision"], "direct_stream");
        assert_eq!(report["transcode_speed"], 0.72);
        row["TranscodeSession"]["subtitleDecision"] = json!("transcode");
        assert_eq!(plex_session(&row)["decision"], "direct_stream");
        row["TranscodeSession"]["subtitleDecision"] = json!("burn");
        assert_eq!(plex_session(&row)["decision"], "transcode");
        row["TranscodeSession"]["subtitleDecision"] = Value::Null;
        row["TranscodeSession"]["audioDecision"] = json!("transcode");
        assert_eq!(plex_session(&row)["decision"], "transcode");
        row["Media"][1]["Part"][0]["Stream"] = json!([]);
        row["TranscodeSession"] = Value::Null;
        assert!(plex_session(&row)["decision"].is_null());
    }

    #[test]
    fn tautulli_labels_and_per_stream_decisions_are_independently_validated() {
        let response = json!({"response":{"result":"success","data":{
            "stream_count":"1", "total_bandwidth":8000, "stream_count_transcode":1,
            "sessions":[{
                "title":"Example Film", "friendly_name":"viewer@example.test", "username":"secret-user",
                "state":"buffering", "transcode_decision":"transcode", "stream_video_decision":"copy",
                "audio_decision":"transcode", "stream_video_codec":"hevc", "stream_audio_codec":"aac",
                "video_codec":"hevc", "audio_codec":"truehd", "view_offset":"50", "duration":"2000",
                "bandwidth":"8000", "transcode_speed":"1.3", "transcode_throttled":0
            }]
        }}});
        let report = summarize_tautulli_activity(&response).unwrap();
        let session = &report["sessions"][0];
        assert_eq!(report["total_bandwidth_kbps"], 8000);
        assert_eq!(session["video_decision"], "copy");
        assert_eq!(session["audio_decision"], "transcode");
        assert_eq!(session["source"]["audio_codec"], "truehd");
        assert_eq!(session["stream_audio_codec"], "aac");
        assert_eq!(session["position_ms"], 50);
        assert_eq!(session["transcode_speed"], 1.3);
        assert!(session["viewer"].is_null());
        assert!(!report.to_string().contains("secret-user"));
    }

    #[test]
    fn listings_bound_rows_and_report_truncation() {
        let rows = vec![json!({"title":"Synthetic Film"}); SESSION_LIMIT + 1];
        let data = json!({"MediaContainer":{"size":rows.len(),"Metadata":rows}});
        let result = summarize_plex_sessions(&data).unwrap();
        assert_eq!(result["total"], SESSION_LIMIT + 1);
        assert_eq!(result["sessions"].as_array().unwrap().len(), SESSION_LIMIT);
        assert_eq!(result["truncated"], true);

        let history = json!({"response":{"result":"success","data":{
            "recordsFiltered":100,"data":[{
                "friendly_name":"Alex", "title":"Synthetic Film", "transcode_decision":"copy",
                "started":100, "stopped":200, "play_duration":80, "percent_complete":63
            }]
        }}});
        let report = summarize_tautulli_history(&history).unwrap();
        let row = &report["history"][0];
        assert_eq!(report["truncated"], true);
        assert_eq!(row["viewer"], "Alex");
        assert_eq!(row["decision"], "direct_stream");
        assert_eq!(row["started_at"], 100);
        assert_eq!(row["stopped_at"], 200);
        assert_eq!(row["play_duration_seconds"], 80);
    }

    #[test]
    fn plex_item_returns_bounded_versions_and_checks_the_rating_key() {
        let versions = vec![
            json!({
                "id":42, "videoCodec":"av1", "audioCodec":"opus", "container":"mkv", "height":1080,
                "Part":[{"key":"/private/media", "file":"/private/media.mkv"}]
            });
            VERSION_LIMIT + 1
        ];
        let response = json!({"MediaContainer":{"size":1,"Metadata":[{
            "ratingKey":"41", "title":"Example Film", "Media":versions
        }]}});
        assert_eq!(summarize_plex_item(&response, 52), Err(INVALID));
        let report = summarize_plex_item(&response, 41).unwrap();
        assert_eq!(report["truncated"], true);
        assert_eq!(report["versions"].as_array().unwrap().len(), VERSION_LIMIT);
        assert_eq!(report["versions"][0]["video_codec"], "av1");
        assert_eq!(report["versions"][0]["audio_codec"], "opus");
        assert!(!report.to_string().contains("/private/media"));
    }

    #[test]
    fn accepts_filtered_tautulli_streams() {
        let data =
            json!({"response":{"result":"success", "data":{"stream_count":"1","sessions":[]}}});
        let report = summarize_tautulli_activity(&data).unwrap();
        assert_eq!(report["total"], 1);
        assert_eq!(report["visible"], 0);
        assert_eq!(report["truncated"], false);
    }

    #[test]
    fn distinguishes_empty_lists_failed_requests_and_invalid_shapes() {
        assert_eq!(
            summarize_plex_sessions(&json!({"MediaContainer":{"size":0}})).unwrap(),
            json!({"total":0,"truncated":false,"sessions":[]})
        );
        assert_eq!(
            summarize_plex_sessions(&json!({"MediaContainer":{"size":1}})),
            Err(INVALID)
        );
        assert_eq!(
            summarize_tautulli_activity(
                &json!({"response":{"result":"error","message":"private"}})
            ),
            Err("upstream_error")
        );
        assert_eq!(
            summarize_tautulli_history(&json!({"response":{"result":"success","data":[]}})),
            Err(INVALID)
        );
    }
}
