use serde_json::{Value, json};

use super::Result;
use crate::safe::{label, number};

// These results contain private provider evidence. The caller must project
// only its explicitly allowed display fields into tool or journal responses.
fn rows<'a>(container: &'a Value, field: &str) -> Result<&'a [Value]> {
    let rows = container[field]
        .as_array()
        .map(Vec::as_slice)
        .ok_or("missing Plex result rows")?;
    let count = rows.len() as u64;
    if number(&container["size"]) != Some(count)
        || container
            .get("totalSize")
            .is_some_and(|v| number(v) != Some(count))
        || container
            .get("offset")
            .is_some_and(|v| number(v) != Some(0))
    {
        return Err("incomplete Plex result rows");
    }
    Ok(rows)
}

fn positive(value: &Value) -> Option<i64> {
    i64::try_from(number(value)?).ok().filter(|id| *id > 0)
}

fn unique<T>(mut matches: impl Iterator<Item = T>) -> Result<T> {
    let first = matches.next().ok_or("Plex target is absent")?;
    if matches.next().is_some() {
        return Err("Plex target is ambiguous");
    }
    Ok(first)
}

fn item(response: &Value, key: i64) -> Result<&Value> {
    let [item] = rows(&response["MediaContainer"], "Metadata")? else {
        return Err("require exactly one Plex item");
    };
    if positive(&item["ratingKey"]) != Some(key)
        || item
            .get("key")
            .is_some_and(|value| value != &format!("/library/metadata/{key}"))
    {
        return Err("Plex item identity mismatch");
    }
    Ok(item)
}

fn section_id(metadata: &Value, item: &Value) -> Result<i64> {
    let ids = [&metadata["MediaContainer"], item]
        .into_iter()
        .filter_map(|row| row.get("librarySectionID"))
        .map(|value| positive(value).ok_or("invalid Plex library identity"))
        .collect::<Result<Vec<_>>>()?;
    match ids.as_slice() {
        [id] => Ok(*id),
        [outer, inner] if outer == inner => Ok(*outer),
        _ => Err("Plex library identity is unconfirmed"),
    }
}

fn valid_opaque_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn opaque_id(value: &Value) -> Option<&str> {
    value.as_str().filter(|id| valid_opaque_id(id))
}

pub(super) fn session(response: &Value, session_key: i64) -> Result<Value> {
    let sessions = rows(&response["MediaContainer"], "Metadata")?;
    let session = unique(
        sessions
            .iter()
            .filter(|row| positive(&row["sessionKey"]) == Some(session_key)),
    )?;
    let id = opaque_id(&session["Session"]["id"]).ok_or("Plex session ID is unconfirmed")?;
    if sessions
        .iter()
        .filter(|row| row["Session"]["id"] == id)
        .count()
        != 1
    {
        return Err("Plex session ID is ambiguous");
    }
    let rating_key = positive(&session["ratingKey"]).ok_or("Plex playback item is unconfirmed")?;
    let viewer_id = number(&session["User"]["id"]).ok_or("Plex viewer identity is unconfirmed")?;
    let device_id = opaque_id(&session["Player"]["machineIdentifier"])
        .ok_or("Plex player identity is unconfirmed")?;
    Ok(json!({
        "session_key": session_key,
        "session_id": id,
        "rating_key": rating_key,
        "viewer_id": viewer_id,
        "device_id": device_id,
        "viewer": label(&session["User"]["title"]),
        "item": label(&session["title"]),
        "device": label(&session["Player"]["title"]),
    }))
}

// Compare Plex's Linux path components without inspecting the local filesystem.
// The calling process may see a different mount or host from Plex.
fn plex_path(value: &Value) -> Result<&str> {
    let path = value.as_str().ok_or("Plex path is missing")?;
    if !path.starts_with('/')
        || path.len() > 4096
        || path.contains('\\')
        || path.chars().any(char::is_control)
        || path[1..]
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."))
    {
        return Err("Plex path is not a canonical absolute Linux path");
    }
    Ok(path)
}

pub(super) fn directory(sections: &Value, metadata: &Value, key: i64) -> Result<Value> {
    let item = item(metadata, key)?;
    if !matches!(item["type"].as_str(), Some("movie" | "episode")) {
        return Err("Plex directory scan requires a movie or episode");
    }
    let section_id = section_id(metadata, item)?;
    let sections = rows(&sections["MediaContainer"], "Directory")?;
    let section = unique(
        sections
            .iter()
            .filter(|row| positive(&row["key"]) == Some(section_id)),
    )?;
    let media = item["Media"]
        .as_array()
        .filter(|list| !list.is_empty())
        .ok_or("Plex item media is missing")?;

    let mut directory = None;
    for version in media {
        let parts = version["Part"]
            .as_array()
            .filter(|list| !list.is_empty())
            .ok_or("Plex media parts are missing")?;
        for part in parts {
            let path = plex_path(&part["file"])?;
            let (parent, _) = path
                .rsplit_once('/')
                .ok_or("Plex media directory is missing")?;
            if directory.is_some_and(|previous| previous != parent) {
                return Err("Plex item spans multiple directories");
            }
            directory = Some(parent);
        }
    }
    let directory = directory.ok_or("Plex media directory is missing")?;
    let locations = section["Location"]
        .as_array()
        .ok_or("Plex library roots are missing")?;
    let mut containing_root = None;
    for location in locations {
        let root = plex_path(&location["path"])?;
        if root == directory {
            return Err("Plex scan would refresh a library root");
        }
        if directory
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
            && containing_root.replace(root).is_some()
        {
            return Err("Plex directory has multiple containing library roots");
        }
    }
    let root = containing_root.ok_or("Plex directory has no containing library root")?;
    Ok(json!({
        "section_id": section_id, "directory": directory, "rating_key": key,
        "root": root, "item_guid": item["guid"].as_str().filter(|guid| guid.len() <= 256),
    }))
}

fn match_guid<'a>(value: &'a Value, kind: &str) -> Option<&'a str> {
    let guid = value.as_str()?;
    let (candidate_kind, id) = guid.strip_prefix("plex://")?.split_once('/')?;
    (candidate_kind == kind && valid_opaque_id(id)).then_some(guid)
}

pub(super) fn candidate(metadata: &Value, matches: &Value, key: i64, choice: i64) -> Result<Value> {
    let item = item(metadata, key)?;
    let kind = crate::safe::choice(&item["type"], &["movie", "show"])
        .ok_or("Plex rematch requires a movie or show")?;
    let section_id = section_id(metadata, item)?;
    let container = &matches["MediaContainer"];
    if container
        .get("librarySectionID")
        .is_some_and(|id| positive(id) != Some(section_id))
    {
        return Err("Plex match library identity mismatch");
    }
    let (rows, label_field) = match (container.get("SearchResult"), container.get("Metadata")) {
        (Some(_), None) => (rows(container, "SearchResult")?, "name"),
        (None, Some(_)) => (rows(container, "Metadata")?, "title"),
        _ => return Err("Plex match response has no unique result list"),
    };
    let selected = choice
        .checked_sub(1)
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| rows.get(index))
        .ok_or("Plex match candidate is absent")?;
    if selected.get("type").is_some_and(|value| value != kind) {
        return Err("Plex match candidate type mismatch");
    }
    let guid =
        match_guid(&selected["guid"], kind).ok_or("Plex match candidate GUID is unconfirmed")?;
    if rows.iter().filter(|row| row["guid"] == guid).count() != 1 || item["guid"] == guid {
        return Err("Plex match candidate is ambiguous or already matched");
    }
    let name = label(&selected[label_field]).ok_or("Plex match candidate name is unconfirmed")?;
    let year = number(&selected["year"])
        .filter(|year| (1..=9999).contains(year))
        .ok_or("Plex match candidate year is unconfirmed")?;
    Ok(json!({
        "rating_key": key, "section_id": section_id, "choice": choice,
        "guid": guid, "name": name, "year": year,
        "current_guid": item["guid"].as_str().filter(|guid| guid.len() <= 256),
        "current_name": label(&item["title"]),
        "current_year": number(&item["year"]).filter(|year| (1..=9999).contains(year)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata() -> Value {
        json!({"MediaContainer": {
            "size": 1, "librarySectionID": 3,
            "Metadata": [{
                "ratingKey": "7", "type": "movie", "guid": "plex://movie/original",
                "title": "Original Movie", "year": 2000,
                "Media": [{"Part": [{"file": "/library/movies/Original Movie/file.mkv"}]}]
            }]
        }})
    }

    fn sections() -> Value {
        json!({"MediaContainer": {
            "size": 1,
            "Directory": [{"key":"3", "Location":[{"path": "/library/movies"}]}]
        }})
    }

    fn sessions() -> Value {
        json!({"MediaContainer": {
            "size": 1, "Metadata": [{
                "sessionKey": "4", "ratingKey": "7", "title": "Original Movie",
                "Session": {"id": "test-session"},
                "User": {"id": "0", "title": "Viewer"},
                "Player": {"machineIdentifier": "test-player", "title": "Living Room"}
            }]
        }})
    }

    #[test]
    fn resolves_only_the_active_session_key_and_opaque_id() {
        let mut response = sessions();
        let evidence = session(&response, 4).unwrap();
        assert_eq!(evidence["session_id"], "test-session");
        assert_eq!(evidence["viewer_id"], 0);
        assert_eq!(evidence["device"], "Living Room");
        assert!(session(&response, 7).is_err());
        let container = &mut response["MediaContainer"];
        let mut second = container["Metadata"][0].clone();
        second["sessionKey"] = json!(5);
        container["Metadata"].as_array_mut().unwrap().push(second);
        container["size"] = json!(2);
        assert!(session(&response, 4).is_err());
    }

    #[test]
    fn session_evidence_uses_only_selected_fields() {
        let mut response = sessions();
        response["MediaContainer"]["Metadata"][0]["Player"]["title"] = json!("host:192.0.2.1");
        let evidence = session(&response, 4).unwrap();
        assert!(evidence["device"].is_null());
        assert!(!evidence.to_string().contains("192.0.2.1"));
    }

    #[test]
    fn only_a_unique_directory_below_the_matching_library_is_eligible() {
        let sections = sections();
        let mut metadata = metadata();
        let resolved = directory(&sections, &metadata, 7).unwrap();
        assert_eq!(resolved["directory"], "/library/movies/Original Movie");
        assert_eq!(resolved["section_id"], 3);
        assert!(directory(&sections, &metadata, 6).is_err());
        let mut overlapping_sections = sections.clone();
        overlapping_sections["MediaContainer"]["Directory"][0]["Location"] =
            json!([{"path": "/library"}, {"path": "/library/movies"}]);
        assert!(directory(&overlapping_sections, &metadata, 7).is_err());

        for path in [
            "/library/movies/file.mkv",
            "/library/movies-backup/Original Movie/file.mkv",
            "/library/movies/../Movies/file.mkv",
            "/library/movies//Original Movie/file.mkv",
            "library/movies/Original Movie/file.mkv",
        ] {
            metadata["MediaContainer"]["Metadata"][0]["Media"][0]["Part"][0]["file"] = json!(path);
            assert!(directory(&sections, &metadata, 7).is_err());
        }
    }

    #[test]
    fn multiple_parts_must_resolve_to_the_same_parent() {
        let mut metadata = metadata();
        let parts = &mut metadata["MediaContainer"]["Metadata"][0]["Media"][0]["Part"];
        parts
            .as_array_mut()
            .unwrap()
            .push(json!({"file": "/library/movies/Original Movie/part2.mkv"}));
        assert!(directory(&sections(), &metadata, 7).is_ok());
        metadata["MediaContainer"]["Metadata"][0]["Media"][0]["Part"][1]["file"] =
            json!("/library/movies/Different Movie/file.mkv");
        assert!(directory(&sections(), &metadata, 7).is_err());
    }

    #[test]
    fn matches_only_the_explicit_unique_provider_choice() {
        let metadata = metadata();
        let mut matches = json!({"MediaContainer": {
            "size": "2", "librarySectionID": 3, "SearchResult": [
                {"guid": "plex://movie/first", "name": "First", "year": 2001},
                {"guid": "plex://movie/second", "name": "Second", "year": "2002"},
            ]
        }});
        let selected = candidate(&metadata, &matches, 7, 2).unwrap();
        assert_eq!(selected["guid"], "plex://movie/second");
        assert_eq!(selected["year"], 2002);
        for index in [i64::MIN, 0, 3] {
            assert!(candidate(&metadata, &matches, 7, index).is_err());
        }
        let second = &mut matches["MediaContainer"]["SearchResult"][1]["guid"];
        *second = json!("plex://movie/first");
        assert!(candidate(&metadata, &matches, 7, 2).is_err());
        matches["MediaContainer"]["SearchResult"][1]["guid"] = json!("plex://show/second");
        assert!(candidate(&metadata, &matches, 7, 2).is_err());
    }
}
