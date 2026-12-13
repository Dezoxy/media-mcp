use reqwest::Method;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    Result, Spec,
    engine::Engine,
    journal::{Record, State},
    operation::{Op, Outcome, Prepared},
    plex::machine_id,
    plex_targets::{candidate, directory, session},
};

const SESSIONS: &str = "/status/sessions";
const TERMINATE: &str = "/status/sessions/terminate";
const SECTIONS: &str = "/library/sections";
const ACKNOWLEDGED: &str = "plex_operation_acknowledged";
const INCONCLUSIVE: &str = "plex_operation_inconclusive";

fn validate(spec: Spec) -> Result<()> {
    if !(1..=i64::from(i32::MAX)).contains(&spec.target) {
        return Err("invalid Plex target");
    }
    match (spec.op, spec.param) {
        (Op::PlexScan | Op::PlexStop, None) => Ok(()),
        (Op::PlexMatch, Some(choice)) if (1..=i64::from(i32::MAX)).contains(&choice) => Ok(()),
        _ => Err("invalid Plex operation parameters"),
    }
}

fn numeric(evidence: &Value, field: &str) -> Result<i64> {
    evidence[field]
        .as_i64()
        .ok_or("missing numeric Plex evidence")
}

fn string<'a>(evidence: &'a Value, field: &str) -> Result<&'a str> {
    evidence[field].as_str().ok_or("missing Plex evidence")
}

fn candidate_fingerprint(evidence: &Value) -> Result<i64> {
    let digest = Sha256::digest(string(evidence, "guid")?.as_bytes());
    let prefix = digest[..8]
        .try_into()
        .map_err(|_| "invalid Plex candidate digest")?;
    Ok((i64::from_be_bytes(prefix) & i64::MAX).max(1))
}

fn prepared(spec: Spec, evidence: Value, machine: &str) -> Result<Prepared> {
    let scope = match spec.op {
        Op::PlexScan => vec![numeric(&evidence, "section_id")?],
        Op::PlexMatch => vec![
            numeric(&evidence, "section_id")?,
            numeric(&evidence, "choice")?,
            numeric(&evidence, "year")?,
            candidate_fingerprint(&evidence)?,
        ],
        Op::PlexStop => vec![
            numeric(&evidence, "rating_key")?,
            numeric(&evidence, "viewer_id")?,
        ],
        _ => return Err("invalid Plex operation"),
    };
    // Engine persists its approval binding digest and numeric scope. Retain
    // raw identities here just for revalidation and the single submission.
    Ok(Prepared {
        scope,
        evidence: json!({"machine": machine, "target": evidence}),
    })
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    validate(spec)?;
    let provider = engine.provider("plex")?;
    let server = provider.get("/", &[]).await?;
    let machine = machine_id(&server)?;
    let item_path = format!("/library/metadata/{}", spec.target);
    let evidence = match (spec.op, spec.param) {
        (Op::PlexStop, None) => {
            let response = provider.get(SESSIONS, &[]).await?;
            session(&response, spec.target)?
        }
        (Op::PlexScan, None) => {
            let (sections, metadata) =
                tokio::try_join!(provider.get(SECTIONS, &[]), provider.get(&item_path, &[]),)?;
            directory(&sections, &metadata, spec.target)?
        }
        (Op::PlexMatch, Some(choice)) => {
            let matches_path = format!("{item_path}/matches");
            let (metadata, (status, matches)) = tokio::try_join!(
                provider.get(&item_path, &[]),
                provider.send(Method::PUT, &matches_path, &[], None),
            )?;
            if status != 200 {
                return Err("unavailable Plex match evidence");
            }
            candidate(&metadata, &matches, spec.target, choice)?
        }
        _ => return Err("invalid Plex operation parameters"),
    };
    prepared(spec, evidence, machine)
}

struct Submission {
    method: Method,
    path: String,
    query: Vec<(&'static str, String)>,
}

fn submission(spec: Spec, fresh: &Prepared) -> Result<Submission> {
    validate(spec)?;
    let target = &fresh.evidence["target"];
    match (spec.op, spec.param) {
        (Op::PlexScan, None) if numeric(target, "rating_key")? == spec.target => Ok(Submission {
            method: Method::POST,
            path: format!("{SECTIONS}/{}/refresh", numeric(target, "section_id")?),
            query: vec![("path", string(target, "directory")?.to_owned())],
        }),
        (Op::PlexMatch, Some(choice))
            if numeric(target, "rating_key")? == spec.target
                && numeric(target, "choice")? == choice =>
        {
            Ok(Submission {
                method: Method::PUT,
                path: format!("/library/metadata/{}/match", spec.target),
                query: vec![
                    ("guid", string(target, "guid")?.to_owned()),
                    ("name", string(target, "name")?.to_owned()),
                    ("year", numeric(target, "year")?.to_string()),
                ],
            })
        }
        (Op::PlexStop, None) if numeric(target, "session_key")? == spec.target => Ok(Submission {
            method: Method::POST,
            path: TERMINATE.to_owned(),
            query: vec![("sessionId", string(target, "session_id")?.to_owned())],
        }),
        _ => Err("Plex execution evidence does not match approval"),
    }
}

fn outcome(status: Option<u16>) -> Outcome {
    if status == Some(200) {
        Outcome::new(State::Accepted, ACKNOWLEDGED)
    } else {
        Outcome::new(State::Unknown, INCONCLUSIVE)
    }
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
    let request = submission(spec, &fresh)?;
    let response = engine
        .provider("plex")?
        .request(request.method, &request.path, &request.query, None)
        .await;
    Ok(outcome(response.ok().map(|http| http.status().as_u16())))
}

pub(super) async fn verify(spec: Spec, _engine: &Engine, record: &Record) -> Result<Outcome> {
    validate(spec)?;
    // None of these endpoints supplies a request-specific completion receipt.
    if record.state == State::Accepted {
        Ok(outcome(Some(200)))
    } else {
        Ok(outcome(None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(op: Op, param: Option<i64>) -> Spec {
        Spec {
            op,
            target: 7,
            param,
        }
    }

    #[test]
    fn scan_dispatch_is_scoped_to_the_pinned_directory() {
        let spec = spec(Op::PlexScan, None);
        let fresh = prepared(
            spec,
            json!({
                "rating_key": 7, "section_id": 3, "directory": "/media/library/movie",
            }),
            "test-machine",
        )
        .unwrap();
        assert_eq!(fresh.scope, [3]);
        let request = submission(spec, &fresh).unwrap();
        assert_eq!(request.method, Method::POST);
        assert_eq!(request.path, "/library/sections/3/refresh");
        assert_eq!(request.query, [("path", "/media/library/movie".to_owned())]);
    }

    #[test]
    fn rematch_keeps_candidate_query_outside_the_numeric_scope() {
        let spec = spec(Op::PlexMatch, Some(2));
        let fresh = prepared(
            spec,
            json!({
                "rating_key": 7, "section_id": 3, "choice": 2, "guid": "plex://movie/example",
                "name": "A Movie", "year": 2000,
            }),
            "test-machine",
        )
        .unwrap();
        assert_eq!(&fresh.scope[..3], &[3, 2, 2000]);
        assert!(fresh.scope[3] > 0);
        let request = submission(spec, &fresh).unwrap();
        assert_eq!(request.method, Method::PUT);
        assert_eq!(request.path, "/library/metadata/7/match");
        assert_eq!(
            request.query,
            [
                ("guid", "plex://movie/example".to_owned()),
                ("name", "A Movie".to_owned()),
                ("year", "2000".to_owned()),
            ]
        );
        assert!(
            submission(
                Spec {
                    param: Some(1),
                    ..spec
                },
                &fresh
            )
            .is_err()
        );
    }

    #[test]
    fn stop_submits_opaque_session_id_instead_of_local_keys() {
        let spec = spec(Op::PlexStop, None);
        let fresh = prepared(
            spec,
            json!({
                "session_key": 7, "rating_key": 21, "viewer_id": 0, "session_id": "opaque-fixture",
            }),
            "test-machine",
        )
        .unwrap();
        assert_eq!(fresh.scope, [21, 0]);
        let request = submission(spec, &fresh).unwrap();
        assert_eq!(request.method, Method::POST);
        assert_eq!(request.path, TERMINATE);
        assert_eq!(request.query, [("sessionId", "opaque-fixture".to_owned())]);
        assert!(submission(Spec { target: 8, ..spec }, &fresh).is_err());
    }

    #[test]
    fn only_a_documented_acknowledgement_is_accepted() {
        assert_eq!(outcome(Some(200)).state, State::Accepted);
        for status in [None, Some(204), Some(404), Some(503)] {
            assert_eq!(outcome(status).state, State::Unknown);
        }
    }
}
