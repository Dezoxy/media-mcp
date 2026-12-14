//! Conditional writes through the recovery helper.
use super::{
    Op, Result, Spec,
    engine::Engine,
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
        // Legacy plans stored a record deletion flag here. Only v2 plans
        // without that argument are eligible.
        (Op::Delete, None) => Ok(("/v2/delete", json!({"id":key}))),
        (Op::Replace, Some(release)) if release > 0 => {
            Ok(("/v2/replace", json!({"id":key,"release_id":release})))
        }
        _ => Err("invalid operation selection"),
    }
}

const PROTOCOL_VERSION: i64 = 2;

pub(super) fn legacy_scope(spec: Spec, scope: &[i64]) -> bool {
    matches!(spec.op, Op::Delete | Op::Replace) && matches!(scope, [_, _, _, _])
}

pub(super) fn require_current_plan(spec: Spec, scope: &[i64]) -> Result<()> {
    if matches!(spec.op, Op::Delete | Op::Replace) {
        if !matches!(scope, [_, _, _, _, PROTOCOL_VERSION]) {
            return Err("recovery plan was created under an obsolete protocol");
        }
        request(spec)?;
    }
    Ok(())
}

pub(super) fn summary(spec: Spec, scope: &[i64]) -> Result<Value> {
    if let [kind @ (1 | 2), item, file, bytes] = scope
        && *bytes > 0
    {
        let (remove_record, release_id) = match (spec.op, spec.param) {
            (Op::Delete, Some(flag @ (0 | 1))) => (flag == 1, None),
            (Op::Replace, Some(release)) if release > 0 => (false, Some(release)),
            _ => return Err("invalid historical recovery scope"),
        };
        return Ok(json!({
            "media_type":if *kind==1{"movie"}else{"episode"},"arr_id":item,"file_id":file,
            "size_bytes":bytes,"remove_record":remove_record,"release_id":release_id,
            "legacy_protocol":true
        }));
    }
    let (_, input) = request(spec)?;
    match (spec.op, scope) {
        (Op::Delete | Op::Replace, [kind, item, file, bytes, PROTOCOL_VERSION])
            if matches!(kind, 1 | 2) && *bytes > 0 =>
        {
            Ok(json!({
            "media_type":if *kind==1{"movie"}else{"episode"},"arr_id":item,"file_id":file,"size_bytes":bytes,
            "link_verified":true,"metadata_verified":true,"remove_record":false,
            "replacement_link_verified":spec.op == Op::Replace,
            "link_restore_requires_torrent":true,"release_id":input["release_id"]
            }))
        }
        _ => Err("invalid conditional scope"),
    }
}
fn validate(spec: Spec, v: &Value) -> Result<Prepared> {
    let (_, mut input) = request(spec)?;
    let token = "revision";
    input[token] = json!(super::guarded::fingerprint(&v[token])?);
    let replacement_link_verified = spec.op == Op::Replace;
    let evidence = json!({"protocol":PROTOCOL_VERSION,"replacement_link_verified":replacement_link_verified,"input":input});
    let scope = match spec.op {
        Op::Delete | Op::Replace => {
            if v["id"] != spec.target
                || v["link_verified"] != true
                || v["metadata_verified"] != true
                || v["replacement_link_verified"] != replacement_link_verified
                || v["remove_record"] != false
                || v["release_id"] != input["release_id"]
            {
                return Err("unconfirmed original link, saved metadata or staged replacement link");
            }
            let kind = match v["media_type"].as_str() {
                Some("movie") => 1,
                Some("episode") => 2,
                _ => return Err("unsupported quarantine scope"),
            };
            vec![
                kind,
                id(&v["arr_id"])?,
                id(&v["file_id"])?,
                v["size"].as_i64().ok_or("invalid enrolled media size")?,
                PROTOCOL_VERSION,
            ]
        }
        _ => return Err("unsupported conditional operation"),
    };
    summary(spec, &scope)?;
    Ok(Prepared { scope, evidence })
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    let provider = engine.provider(spec.op.provider())?;
    let (path, input) = request(spec)?;
    let (status, v) = provider
        .send(Method::POST, &format!("{path}/preview"), &[], Some(&input))
        .await?;
    if status != 200 {
        return Err("conditional operation unavailable");
    }
    validate(spec, &v)
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
    let provider = engine.provider(spec.op.provider())?;
    let (path, _) = request(spec)?;
    let input = &fresh.evidence["input"];
    let (code, v) = provider.send(Method::POST, path, &[], Some(input)).await?;
    let result = match (spec.op, code) {
        (Op::Delete | Op::Replace, 200)
            if v["status"] == "completed"
                && validate(spec, &v)
                    .is_ok_and(|p| p.scope == fresh.scope && p.evidence == fresh.evidence) =>
        {
            let note = match spec.op {
                Op::Replace => "link_replaced_reindex_separately",
                Op::Delete => "link_quarantined_reindex_separately",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_delete_plans_remain_inspectable_and_cannot_be_sent() {
        for flag in [0, 1] {
            let spec = Spec {
                op: Op::Delete,
                target: 42,
                param: Some(flag),
            };
            let scope = [1, 41, 43, 1024];
            let historical = summary(spec, &scope).unwrap();
            assert_eq!(historical["remove_record"], flag == 1);
            assert_eq!(historical["legacy_protocol"], true);
            assert!(historical.get("link_verified").is_none());
            assert!(require_current_plan(spec, &scope).is_err());
            assert!(request(spec).is_err());
        }
    }
}
