//! Conditional writes through the recovery helper.
use super::{
    Op, Result, Spec,
    engine::Engine,
    journal::{Record, State},
    operation::{Kind, Outcome, Prepared},
};
use reqwest::Method;
use serde_json::{Value, json};

fn id(v: &Value) -> Result<i64> {
    v.as_i64()
        .filter(|n| (1..=i64::from(i32::MAX)).contains(n))
        .ok_or("invalid target evidence")
}

const ENROLLED_PROTOCOL: i64 = 2;
const AUTOMATIC_PROTOCOL: i64 = 3;
// Keep the media type in the existing journal argument, above every valid v2
// release ID. Zero in the release component means no release was selected.
const RELEASE_RANGE: i64 = i32::MAX as i64 + 1;

pub(super) fn automatic_param(kind: Kind, release: Option<i32>) -> Result<i64> {
    if release.is_some_and(|id| id <= 0) {
        return Err("invalid release selection");
    }
    let kind = match kind {
        Kind::Movie => 1,
        Kind::Episode => 2,
    };
    Ok(kind * RELEASE_RANGE + i64::from(release.unwrap_or(0)))
}

fn automatic_selection(spec: Spec) -> Option<(i64, &'static str, i64)> {
    if !matches!(spec.op, Op::Delete | Op::Replace) {
        return None;
    }
    let param = spec.param?;
    let kind = param / RELEASE_RANGE;
    let media_type = match kind {
        1 => "movie",
        2 => "episode",
        _ => return None,
    };
    Some((kind, media_type, param % RELEASE_RANGE))
}

pub(super) fn is_automatic(spec: Spec) -> bool {
    automatic_selection(spec).is_some()
}

pub(super) fn is_discovery(spec: Spec) -> bool {
    spec.op == Op::Replace && automatic_selection(spec).is_some_and(|(_, _, release)| release == 0)
}

pub(super) fn impact(op: Op, automatic: bool) -> &'static str {
    match (automatic, op) {
        (true, Op::Delete) => {
            "Save the original link text and Arr metadata, then remove one Arr library symlink. Retain the Arr record. Restoring the link depends on torrent availability. Reconcile indexing separately."
        }
        (true, Op::Replace) => {
            "Save the original link text and Arr metadata, then replace one Arr library symlink using the selected Flodni candidate. Torrent availability is unverified. Retain the Arr record and reconcile indexing separately."
        }
        _ => op.impact(),
    }
}

fn request(spec: Spec) -> Result<(&'static str, Value)> {
    let key = spec.target;
    if let Some((_, media_type, release)) = automatic_selection(spec) {
        return match (spec.op, release) {
            (Op::Delete, 0) => Ok(("/v3/delete", json!({"media_type":media_type,"id":key}))),
            (Op::Replace, 1..) => Ok((
                "/v3/replace",
                json!({"media_type":media_type,"id":key,"release_id":release}),
            )),
            _ => Err("invalid automatic operation selection"),
        };
    }
    match (spec.op, spec.param) {
        // Legacy plans stored a record deletion flag here. Only v2 plans
        // without that argument are eligible.
        (Op::Delete, None) => Ok(("/v2/delete", json!({"id":key}))),
        (Op::Replace, Some(release)) if (1..RELEASE_RANGE).contains(&release) => {
            Ok(("/v2/replace", json!({"id":key,"release_id":release})))
        }
        _ => Err("invalid operation selection"),
    }
}

fn protocol(spec: Spec) -> i64 {
    if is_automatic(spec) {
        AUTOMATIC_PROTOCOL
    } else {
        ENROLLED_PROTOCOL
    }
}

pub(super) fn legacy_scope(spec: Spec, scope: &[i64]) -> bool {
    matches!(spec.op, Op::Delete | Op::Replace) && matches!(scope, [_, _, _, _])
}

pub(super) fn require_current_plan(spec: Spec, scope: &[i64]) -> Result<()> {
    if matches!(spec.op, Op::Delete | Op::Replace) {
        if !matches!(scope, [_, _, _, _, version] if *version == protocol(spec)) {
            return Err("recovery plan was created under an obsolete protocol");
        }
        summary(spec, scope)?;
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
    let [kind @ (1 | 2), item, file, bytes, version] = scope else {
        return Err("invalid conditional scope");
    };
    if *version != protocol(spec) || *bytes <= 0 {
        return Err("invalid conditional scope");
    }
    if let Some((expected_kind, _, _)) = automatic_selection(spec)
        && (*kind != expected_kind || *item != spec.target)
    {
        return Err("invalid automatic target evidence");
    }
    let mut result = json!({
        "media_type":if *kind==1{"movie"}else{"episode"},"arr_id":item,"file_id":file,"size_bytes":bytes,
        "link_verified":true,"remove_record":false,
        "link_restore_requires_torrent":true,"release_id":input["release_id"]
    });
    if is_automatic(spec) {
        result["automatic_links"] = json!(true);
        result["arr_metadata_verified"] = json!(true);
        result["replacement_candidate_verified"] = json!(spec.op == Op::Replace);
    } else {
        result["metadata_verified"] = json!(true);
        result["replacement_link_verified"] = json!(spec.op == Op::Replace);
    }
    Ok(result)
}
fn validate(spec: Spec, v: &Value) -> Result<Prepared> {
    let (_, mut input) = request(spec)?;
    let token = "revision";
    input[token] = json!(super::guarded::fingerprint(&v[token])?);
    let replacement_link_verified = spec.op == Op::Replace;
    let evidence = json!({"protocol":protocol(spec),"replacement_link_verified":replacement_link_verified,"input":input});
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
                protocol(spec),
            ]
        }
        _ => return Err("unsupported conditional operation"),
    };
    summary(spec, &scope)?;
    Ok(Prepared { scope, evidence })
}

pub(super) async fn discover(spec: Spec, engine: &Engine) -> Result<Value> {
    let provider = engine.provider("recovery")?;
    let (_, media_type, _) = automatic_selection(spec)
        .filter(|_| provider.automatic_links && is_discovery(spec))
        .ok_or("automatic release discovery disabled")?;
    let input = json!({"media_type":media_type,"id":spec.target});
    let (status, response) = provider
        .send(Method::POST, "/v3/candidates", &[], Some(&input))
        .await?;
    if status != 200 || response["availability_verified"] != false {
        return Err("release candidate metadata unavailable");
    }
    let rows = response["candidates"]
        .as_array()
        .ok_or("invalid release candidates")?;
    let mut seen = std::collections::BTreeSet::new();
    let candidates: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            let release_id = i32::try_from(id(&row["release_id"]).ok()?).ok()?;
            let label = crate::safe::label(&row["label"])?;
            let contains_hash = label
                .split(|c: char| !c.is_ascii_hexdigit())
                .any(|run| run.len() >= 32);
            if contains_hash
                || engine.tokens().any(|token| label.contains(token))
                || !seen.insert(release_id)
            {
                return None;
            }
            Some(json!({"release_id":release_id,"label":label}))
        })
        .take(10)
        .collect();
    Ok(json!({"candidates":candidates,"availability_verified":false}))
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    let provider = engine.provider(spec.op.provider())?;
    if provider.automatic_links != is_automatic(spec) {
        return Err("recovery protocol changed");
    }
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
    if provider.automatic_links != is_automatic(spec) {
        return Err("recovery protocol changed");
    }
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
                Op::Delete if is_automatic(spec) => "link_removed_reindex_separately",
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
