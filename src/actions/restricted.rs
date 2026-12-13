//! Operations requiring conditional provider writes. Never fall back to the
//! unguarded provider endpoints, even if a patch is missing.
use super::{
    Op, Result, Spec,
    engine::{Engine, now},
    journal::{Record, State},
    operation::{Outcome, Prepared},
};
use reqwest::Method;
use serde_json::{Value, json};

fn id(v: &Value) -> Result<i64> {
    v.as_i64()
        .filter(|n| (1..=i64::from(i32::MAX)).contains(n))
        .ok_or("invalid target evidence")
}

fn request(spec: Spec) -> Result<(&'static str, Value)> {
    let key = spec.target;
    match (spec.op, spec.param) {
        (Op::WizCreate, Some(lib)) if lib > 0 => Ok((
            "/api/guarded-invitations/create",
            json!({"server_id":key,"library_id":lib}),
        )),
        (Op::WizRevoke, None) => Ok(("/api/guarded-invitations/revoke", json!({"id":key}))),
        (Op::Delete, Some(flag @ (0 | 1))) => {
            Ok(("/v1/delete", json!({"id":key,"remove_record":flag==1})))
        }
        (Op::Replace, Some(release)) if release > 0 => {
            Ok(("/v1/replace", json!({"id":key,"release_id":release})))
        }
        (Op::Download, Some(n)) if n >= 2 && n / 2 <= i64::from(i32::MAX) => Ok(if n % 2 == 0 {
            (
                "/api/providers/movies/guarded",
                json!({"radarrid":key,"candidateid":n/2}),
            )
        } else {
            (
                "/api/providers/episodes/guarded",
                json!({"episodeid":key,"candidateid":n/2}),
            )
        }),
        _ => Err("invalid operation selection"),
    }
}

pub(super) fn summary(spec: Spec, scope: &[i64]) -> Result<Value> {
    let (_, input) = request(spec)?;
    match (spec.op, scope) {
        (Op::WizCreate, [server, library])
            if input["server_id"] == *server && input["library_id"] == *library =>
        {
            Ok(
                json!({"server_id":server,"library_id":library,"single_use":true,"redemption_hours":24,"admin":false}),
            )
        }
        (Op::WizRevoke, [server, library]) => Ok(
            json!({"invitation_id":spec.target,"server_id":server,"library_id":library,"unused_only":true}),
        ),
        (Op::Download, [language, forced, hi])
            if matches!(forced, 0 | 1) && matches!(hi, 0 | 1) =>
        {
            Ok(json!({
            "media_type":if input.get("radarrid").is_some(){"movie"}else{"episode"},
            "candidate_id":input["candidateid"],"language":super::guarded::decode(*language)?,"forced":*forced==1,"hearing_impaired":*hi==1,"overwrite":false
            }))
        }
        (Op::Delete | Op::Replace, [kind, item, file, bytes])
            if matches!(kind, 1 | 2) && *bytes > 0 =>
        {
            Ok(json!({
            "media_type":if *kind==1{"movie"}else{"episode"},"arr_id":item,"file_id":file,"size_bytes":bytes,
            "offline_copy_verified":true,"metadata_verified":true,"remove_record":input["remove_record"]==true,"release_id":input["release_id"]
            }))
        }
        _ => Err("invalid conditional scope"),
    }
}
fn validate(spec: Spec, v: &Value) -> Result<Prepared> {
    let (_, mut input) = request(spec)?;
    let token = if spec.op == Op::Download {
        "fingerprint"
    } else {
        "revision"
    };
    input[token] = json!(super::guarded::fingerprint(&v[token])?);
    let mut evidence = json!({"input":input});
    let scope = match spec.op {
        Op::WizCreate | Op::WizRevoke => {
            if spec.op == Op::WizRevoke && v["id"] != spec.target {
                return Err("invitation changed");
            }
            vec![id(&v["server_id"])?, id(&v["library_id"])?]
        }
        Op::Download => {
            if v["id"] != spec.target || v["candidateId"] != input["candidateid"] {
                return Err("candidate changed");
            }
            evidence["provider"] =
                json!(provider_name(&v["provider"]).ok_or("invalid provider name")?);
            vec![
                super::guarded::language(&v["language"])?,
                i64::from(v["forced"].as_bool().ok_or("missing forced flag")?),
                i64::from(
                    v["hearingImpaired"]
                        .as_bool()
                        .ok_or("missing hearing flag")?,
                ),
            ]
        }
        Op::Delete | Op::Replace => {
            if v["id"] != spec.target
                || v["offline_verified"] != true
                || v["metadata_verified"] != true
                || v["remove_record"] != (input["remove_record"] == true)
                || v["release_id"] != input["release_id"]
            {
                return Err("unconfirmed recovery copy");
            }
            let kind = match v["media_type"].as_str() {
                Some("movie") => 1,
                Some("episode") if v["remove_record"] == false => 2,
                _ => return Err("unsupported deletion scope"),
            };
            vec![
                kind,
                id(&v["arr_id"])?,
                id(&v["file_id"])?,
                v["size"].as_i64().ok_or("invalid backup size")?,
            ]
        }
        _ => return Err("unsupported conditional operation"),
    };
    summary(spec, &scope)?;
    Ok(Prepared { scope, evidence })
}

fn provider_name(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        (1..=48).contains(&s.len())
            && s.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    })
}
pub(super) fn candidate(entry: &Value) -> Option<Value> {
    let key = id(&entry["guarded_candidate_id"]).ok()?;
    let provider = provider_name(&entry["provider"])?;
    let lang = super::guarded::language(&entry["language"]).ok()?;
    Some(
        json!({"candidate_id":key,"provider":provider,"language":super::guarded::decode(lang).ok()?}),
    )
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    let provider = engine.provider(spec.op.provider())?;
    let (path, input) = request(spec)?;
    let v = if spec.op == Op::Download {
        let query: Vec<_> = input
            .as_object()
            .ok_or("invalid selection")?
            .iter()
            .map(|(k, v)| (k.as_str(), v.to_string()))
            .collect();
        provider.get(path, &query).await?
    } else {
        let (status, v) = provider
            .send(Method::POST, &format!("{path}/preview"), &[], Some(&input))
            .await?;
        if status != 200 {
            return Err("conditional operation unavailable");
        }
        v
    };
    validate(spec, &v)
}

fn invite(v: &Value, input: &Value, origin: &str, t: i64) -> Result<Outcome> {
    let created = v["created"]
        .as_i64()
        .filter(|n| n.abs_diff(t) <= 60)
        .ok_or("invalid creation time")?;
    let code = v["url"]
        .as_str()
        .and_then(|u| u.strip_prefix("/j/"))
        .filter(|s| {
            s.len() == 10
                && s.bytes()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        })
        .ok_or("invalid invitation")?;
    if v["unlimited"] != false
        || v["expires"] != created + 86400
        || v["server_id"] != input["server_id"]
        || v["library_id"] != input["library_id"]
    {
        return Err("unexpected invitation scope");
    }
    let mut outcome = Outcome::new(State::Verified, "guarded_invitation_created");
    outcome.job = Some(id(&v["id"])?);
    outcome.delivery =
        Some(json!({"invitation_url":format!("{origin}/j/{code}"),"expires_at":v["expires"]}));
    Ok(outcome)
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
    let provider = engine.provider(spec.op.provider())?;
    let (path, _) = request(spec)?;
    let input = &fresh.evidence["input"];
    let (code, v) = provider.send(Method::POST, path, &[], Some(input)).await?;
    let result = match (spec.op, code) {
        (Op::WizCreate, 201) => invite(
            &v,
            input,
            provider
                .invitation_origin
                .as_deref()
                .ok_or("missing invitation origin")?,
            now()?,
        )?,
        (Op::WizRevoke, 200) if v["id"] == spec.target && v["revoked"] == true => {
            Outcome::new(State::Verified, "unused_invitation_revoked")
        }
        (Op::Download | Op::Delete | Op::Replace, 200)
            if v["status"] == "completed"
                && validate(spec, &v)
                    .is_ok_and(|p| p.scope == fresh.scope && p.evidence == fresh.evidence) =>
        {
            let note = match spec.op {
                Op::Replace => "file_replaced_reindex_separately",
                Op::Delete if spec.param == Some(1) => "link_quarantined_record_removed",
                Op::Delete => "link_quarantined_reindex_separately",
                Op::Download => "subtitle_created",
                _ => return Err("unsupported conditional write"),
            };
            Outcome::new(State::Verified, note)
        }
        _ => Outcome::new(State::Unknown, "conditional_write_unconfirmed"),
    };
    Ok(result)
}
pub(super) async fn verify(_spec: Spec, _engine: &Engine, _record: &Record) -> Result<Outcome> {
    // A link or write receipt must never be regenerated during reconciliation.
    Ok(Outcome::new(
        State::Unknown,
        "conditional_write_unconfirmed",
    ))
}
