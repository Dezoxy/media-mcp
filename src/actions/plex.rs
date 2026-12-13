use reqwest::Method;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    Result, Spec,
    engine::Engine,
    journal::{Record, State},
    operation::{Op, Outcome, Prepared},
};

const METADATA: &str = "/library/metadata";
const ACKNOWLEDGED: &str = "plex_refresh_acknowledged";
const INCONCLUSIVE: &str = "plex_refresh_inconclusive";

fn item_path(spec: Spec) -> Result<String> {
    if spec.op != Op::PlexRefresh
        || spec.param.is_some()
        || !(1..=i32::MAX as i64).contains(&spec.target)
    {
        return Err("invalid Plex rating key");
    }
    Ok(format!("{METADATA}/{}", spec.target))
}

fn number(value: &Value, min: i64) -> Result<i64> {
    crate::safe::number(value)
        .and_then(|id| i64::try_from(id).ok())
        .filter(|id| (min..=i32::MAX as i64).contains(id))
        .ok_or("missing numeric Plex identity")
}

fn identifier(text: &str, min: usize) -> bool {
    (min..=128).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub(super) fn machine_id(response: &Value) -> Result<&str> {
    response["MediaContainer"]["machineIdentifier"]
        .as_str()
        .filter(|id| identifier(id, 12))
        .ok_or("Plex server identity is unconfirmed")
}

fn section_id(container: &Value, item: &Value) -> Result<i64> {
    let read = |value: &Value| {
        value
            .get("librarySectionID")
            .map(|id| number(id, 1))
            .transpose()
    };
    let outer = read(container)?;
    let inner = read(item)?;
    if outer
        .zip(inner)
        .is_some_and(|(first, second)| first != second)
    {
        return Err("conflicting Plex library identity");
    }
    outer
        .or(inner)
        .ok_or("Plex library identity is unconfirmed")
}

fn section_uuid(value: &Value) -> Result<Option<&str>> {
    value
        .get("librarySectionUUID")
        .map(|id| {
            id.as_str()
                .filter(|uuid| {
                    uuid.len() == 36
                        && uuid.bytes().enumerate().all(|(i, byte)| {
                            if matches!(i, 8 | 13 | 18 | 23) {
                                byte == b'-'
                            } else {
                                byte.is_ascii_hexdigit()
                            }
                        })
                })
                .ok_or("invalid Plex library identity")
        })
        .transpose()
}

fn item_identity(server: &Value, response: &Value, target: i64, path: &str) -> Result<Prepared> {
    let server = machine_id(server)?;
    let container = &response["MediaContainer"];
    let [item] = container["Metadata"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or("Plex item metadata is unconfirmed")?
    else {
        return Err("require exactly one Plex item");
    };
    if number(&container["size"], 0)? != 1
        || container
            .get("totalSize")
            .is_some_and(|v| crate::safe::number(v) != Some(1))
        || container
            .get("offset")
            .is_some_and(|v| crate::safe::number(v) != Some(0))
        || container
            .get("identifier")
            .is_some_and(|v| v != "com.plexapp.plugins.library")
        || number(&item["ratingKey"], 1)? != target
        || item.get("key").is_some_and(|key| key != path)
    {
        return Err("Plex item identity mismatch");
    }
    let section = section_id(container, item)?;
    let outer_uuid = section_uuid(container)?;
    let inner_uuid = section_uuid(item)?;
    if outer_uuid
        .zip(inner_uuid)
        .is_some_and(|(first, second)| !first.eq_ignore_ascii_case(second))
    {
        return Err("conflicting Plex library identity");
    }
    let section_uuid = outer_uuid.or(inner_uuid).map(str::to_ascii_lowercase);
    let (scope, guid_prefix) = match item["type"].as_str() {
        Some("movie") => (vec![1, section], "plex://movie/"),
        Some("episode") => {
            let season_key = number(&item["parentRatingKey"], 1)?;
            let series_key = number(&item["grandparentRatingKey"], 1)?;
            if season_key == series_key || season_key == target || series_key == target {
                return Err("conflicting Plex episode identity");
            }
            (
                vec![
                    4,
                    section,
                    season_key,
                    series_key,
                    number(&item["parentIndex"], 0)?,
                    number(&item["index"], 0)?,
                ],
                "plex://episode/",
            )
        }
        _ => return Err("Plex refresh requires a movie or episode"),
    };
    let guid = item["guid"]
        .as_str()
        .filter(|guid| {
            guid.strip_prefix(guid_prefix)
                .is_some_and(|id| identifier(id, 1))
        })
        .ok_or("stable Plex item GUID is unconfirmed")?;
    // The local preview shows only numeric scope. Include a fingerprint of
    // upstream anchors in the binding to detect a reused key or changed server.
    let anchors = serde_json::to_vec(&(server, section_uuid, guid))
        .map_err(|_| "invalid Plex identity evidence")?;
    Ok(Prepared {
        scope,
        evidence: json!(Sha256::digest(anchors).as_slice()),
    })
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    let path = item_path(spec)?;
    let provider = engine.provider("plex")?;
    let server = provider.get("/", &[]).await?;
    let item = provider.get(&path, &[]).await?;
    item_identity(&server, &item, spec.target, &path)
}

fn refresh_outcome(status: Option<u16>) -> Outcome {
    if status == Some(200) {
        Outcome::new(State::Accepted, ACKNOWLEDGED)
    } else {
        Outcome::new(State::Unknown, INCONCLUSIVE)
    }
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, _fresh: Prepared) -> Result<Outcome> {
    let path = format!("{}/refresh", item_path(spec)?);
    let response = engine
        .provider("plex")?
        .request(Method::PUT, &path, &[], None)
        .await;
    // The endpoint acknowledges with HTTP 200 and can return a non-JSON
    // body. The status alone is sufficient for acceptance.
    Ok(refresh_outcome(
        response.ok().map(|http| http.status().as_u16()),
    ))
}

pub(super) async fn verify(spec: Spec, _engine: &Engine, record: &Record) -> Result<Outcome> {
    item_path(spec)?;
    // Other writers can change item metadata. This endpoint supplies no
    // request-specific receipt or completion signal.
    Ok(if record.state == State::Accepted {
        Outcome::new(State::Accepted, ACKNOWLEDGED)
    } else {
        Outcome::new(State::Unknown, INCONCLUSIVE)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: i64 = 42;
    const ITEM_PATH: &str = "/library/metadata/42";
    const UUID: &str = "70cb5089-b165-429b-809a-9e0a31493abf";

    fn server() -> Value {
        json!({"MediaContainer":{"machineIdentifier":"synthetic-plex-instance"}})
    }

    fn movie() -> Value {
        json!({"MediaContainer":{
            "size":"1", "librarySectionID":"9", "librarySectionUUID":UUID,
            "identifier":"com.plexapp.plugins.library",
            "Metadata":[{"ratingKey":"42", "key":ITEM_PATH,
                         "type":"movie", "guid":"plex://movie/synthetic-movie"}]
        }})
    }

    fn episode() -> Value {
        let mut item = movie();
        item["MediaContainer"]["Metadata"][0] = json!({
            "ratingKey":42, "type":"episode", "guid":"plex://episode/synthetic-episode",
            "parentRatingKey":"111", "grandparentRatingKey":110, "parentIndex":0, "index":3,
        });
        item
    }

    fn identity(server: &Value, item: &Value) -> Result<Prepared> {
        item_identity(server, item, KEY, ITEM_PATH)
    }

    #[test]
    fn scope_is_one_local_movie_or_episode() {
        assert_eq!(identity(&server(), &movie()).unwrap().scope, [1, 9]);
        assert_eq!(
            identity(&server(), &episode()).unwrap().scope,
            [4, 9, 111, 110, 0, 3]
        );
        let mut changed = episode();
        changed["MediaContainer"]["Metadata"][0]["index"] = json!(0);
        assert_eq!(
            identity(&server(), &changed).unwrap().scope,
            [4, 9, 111, 110, 0, 0]
        );
        changed["MediaContainer"]["Metadata"][0]["parentRatingKey"] = json!(42);
        assert!(identity(&server(), &changed).is_err());
        changed["MediaContainer"]["Metadata"][0]["parentRatingKey"] = json!(110);
        assert!(identity(&server(), &changed).is_err());
    }

    #[test]
    fn rejects_ambiguous_malformed_and_non_item_responses() {
        for (field, invalid) in [
            ("size", json!(0)),
            ("Metadata", json!([])),
            ("offset", json!(1)),
            ("totalSize", json!(2)),
            ("identifier", json!("com.plexapp.plugins.other")),
            ("librarySectionID", json!(0)),
            ("librarySectionUUID", json!("mistyped")),
        ] {
            let mut item = movie();
            item["MediaContainer"][field] = invalid;
            assert!(identity(&server(), &item).is_err(), "{field}");
        }
        let mut duplicate = movie();
        duplicate["MediaContainer"]["Metadata"] = json!([
            duplicate["MediaContainer"]["Metadata"][0],
            duplicate["MediaContainer"]["Metadata"][0],
        ]);
        assert!(identity(&server(), &duplicate).is_err());
        for (field, invalid) in [
            ("ratingKey", json!(123)),
            ("type", json!("show")),
            ("key", json!("/library/sections/9")),
            ("guid", json!("plex://episode/wrong-type")),
            ("guid", json!("plex://movie/escaped?token=fixture")),
            ("guid", json!("local://42")),
            ("librarySectionID", json!(10)),
            (
                "librarySectionUUID",
                json!("70cb5089-b165-429b-809a-9e0a31493aba"),
            ),
        ] {
            let mut item = movie();
            item["MediaContainer"]["Metadata"][0][field] = invalid;
            assert!(identity(&server(), &item).is_err(), "{field}");
        }
    }

    #[test]
    fn fingerprint_binds_private_server_item_and_library_identifiers() {
        let original = identity(&server(), &movie()).unwrap();
        let mut changed_server = server();
        changed_server["MediaContainer"]["machineIdentifier"] = json!("synthetic-other-instance");
        assert_ne!(
            original.evidence,
            identity(&changed_server, &movie()).unwrap().evidence
        );
        assert!(identity(&json!({"MediaContainer":{}}), &movie()).is_err());

        let mut changed_item = movie();
        changed_item["MediaContainer"]["Metadata"][0]["guid"] =
            json!("plex://movie/synthetic-other");
        assert_ne!(
            original.evidence,
            identity(&server(), &changed_item).unwrap().evidence
        );
        let mut changed_section = movie();
        changed_section["MediaContainer"]["librarySectionUUID"] =
            json!("70cb5089-b165-429b-809a-9e0a31493aba");
        assert_ne!(
            original.evidence,
            identity(&server(), &changed_section).unwrap().evidence
        );
        let hash = original.evidence.as_array().unwrap();
        assert_eq!(hash.len(), 32);
        assert!(
            hash.iter()
                .all(|value| value.as_u64().is_some_and(|byte| byte <= 255))
        );
    }

    #[test]
    fn incidental_metadata_changes_leave_identity_unchanged() {
        let original = identity(&server(), &movie()).unwrap();
        let mut changed = movie();
        changed["MediaContainer"]["Metadata"][0]["updatedAt"] = json!(172345);
        changed["MediaContainer"]["Metadata"][0]["title"] = json!("Changed metadata");
        changed["MediaContainer"]["Metadata"][0]["Media"] = json!([{"id":7}]);
        let observed = identity(&server(), &changed).unwrap();
        assert_eq!(original.scope, observed.scope);
        assert_eq!(original.evidence, observed.evidence);
    }

    #[test]
    fn only_exact_http_200_acknowledges_and_no_status_verifies() {
        assert_eq!(refresh_outcome(Some(200)).state, State::Accepted);
        for status in [
            None,
            Some(201),
            Some(202),
            Some(204),
            Some(301),
            Some(404),
            Some(503),
        ] {
            let result = refresh_outcome(status);
            assert_eq!(result.state, State::Unknown);
            assert_eq!(result.note, INCONCLUSIVE);
            assert!(result.job.is_none());
        }
    }

    #[test]
    fn route_accepts_only_one_positive_numeric_rating_key() {
        let spec = Spec {
            op: Op::PlexRefresh,
            target: KEY,
            param: None,
        };
        assert_eq!(item_path(spec).as_deref(), Ok(ITEM_PATH));
        for target in [0, -1, i64::from(i32::MAX) + 1] {
            assert!(item_path(Spec { target, ..spec }).is_err());
        }
        assert!(
            item_path(Spec {
                param: Some(1),
                ..spec
            })
            .is_err()
        );
    }
}
