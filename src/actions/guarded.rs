//! Exact-target operations whose providers enforce the final write preconditions.
use super::{
    Op, Result, Spec, active,
    engine::Engine,
    journal::{Record, State},
    operation::{Outcome, Prepared},
};
use reqwest::Method;
use serde_json::{Value, json};

pub(super) fn fingerprint(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
        })
        .ok_or("provider did not bind target")
}

fn file_action(op: Op) -> Result<(&'static str, &'static str)> {
    match op {
        Op::Warm => Ok(("retry-warmup", "queued")),
        Op::Evict => Ok(("evict-cache", "evicted")),
        Op::Repair => Ok(("repair", "repaired")),
        _ => Err("invalid file operation"),
    }
}

pub(super) fn language(value: &Value) -> Result<i64> {
    let text = value
        .as_str()
        .filter(|s| (2..=3).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase()))
        .ok_or("invalid language")?;
    Ok(text.bytes().fold(0, |n, b| n * 256 + i64::from(b)))
}
pub(super) fn decode(n: i64) -> Result<String> {
    let text = String::from_utf8(
        n.to_be_bytes()
            .into_iter()
            .skip_while(|c| *c == 0)
            .collect(),
    )
    .map_err(|_| "invalid language")?;
    if language(&json!(text))? != n {
        return Err("invalid language");
    }
    Ok(text)
}

pub(super) fn summary(spec: Spec, scope: &[i64]) -> Result<Value> {
    match (spec.op, spec.param, scope) {
        (Op::Translate | Op::Retry, param, [kind, source, target])
            if matches!(kind, 1 | 2)
                && source != target
                && (if spec.op == Op::Translate {
                    param == Some(*kind)
                } else {
                    param.is_none()
                }) =>
        {
            Ok(json!({
            "media_type":if *kind==1{"movie"}else{"episode"},"source_language":decode(*source)?,"target_language":decode(*target)?,"provider":"openai","per_job_cost_cap":false,"overwrite":false
            }))
        }
        (Op::Warm | Op::Evict | Op::Repair, Some(1), [tmdb, file, index, replacement]) => Ok(
            json!({"radarr_id":spec.target,"tmdb_id":tmdb,"file_id":file,"file_index":index,"replacement_index":replacement}),
        ),
        (
            Op::Warm | Op::Evict | Op::Repair,
            Some(2),
            [series, season, episode, file, index, replacement],
        ) => Ok(
            json!({"sonarr_episode_id":spec.target,"series_id":series,"season":season,"episode":episode,"file_id":file,"file_index":index,"replacement_index":replacement}),
        ),
        _ => Err("invalid guarded scope"),
    }
}
fn translation(spec: Spec) -> Result<(&'static str, Value)> {
    match (spec.op, spec.param) {
        (Op::Translate, Some(kind @ (1 | 2))) => Ok((
            "start",
            json!({"id":spec.target,"mediaType":if kind==1{"Movie"}else{"Episode"}}),
        )),
        (Op::Retry, None) => Ok(("retry", json!({"id":spec.target}))),
        _ => Err("invalid translation selection"),
    }
}
fn translation_plan(spec: Spec, v: &Value) -> Result<Prepared> {
    if v["provider"] != "openai" {
        return Err("unexpected translation provider");
    }
    let model = v["model"]
        .as_str()
        .filter(|name| {
            (1..=128).contains(&name.len())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        })
        .ok_or("invalid translation model")?;
    let kind = match v["mediaType"].as_str() {
        Some("Movie") => 1,
        Some("Episode") => 2,
        _ => return Err("unknown media type"),
    };
    if v["id"] != spec.target {
        return Err("translation identity changed");
    }
    let scope = vec![
        kind,
        language(&v["sourceLanguage"])?,
        language(&v["targetLanguage"])?,
    ];
    summary(spec, &scope)?;
    Ok(Prepared {
        scope,
        evidence: json!({"model":model,"fingerprint":fingerprint(&v["fingerprint"])?}),
    })
}
fn file_plan(spec: Spec, mut resolved: Prepared, input: Value, v: &Value) -> Result<Prepared> {
    if v["eligible"] != true
        || ["hash", "file_index", "path", "action"]
            .iter()
            .any(|k| v[*k] != input[*k])
        || v["size"] != resolved.evidence["size"]
    {
        return Err("file action is ineligible");
    }
    let replacement = match (spec.op, v["replacement_file_index"].as_i64()) {
        (Op::Repair, Some(n)) if n > 0 && n <= i64::from(i32::MAX) && v["file_index"] != n => n,
        (Op::Warm | Op::Evict, None) if v["replacement_file_index"].is_null() => 0,
        _ => return Err("invalid replacement evidence"),
    };
    resolved.scope.push(replacement);
    summary(spec, &resolved.scope)?;
    resolved.evidence = json!({"hash":input["hash"],"file_index":input["file_index"],"path":input["path"],"preview_id":fingerprint(&v["preview_id"])?});
    Ok(resolved)
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    if matches!(spec.op, Op::Translate | Op::Retry) {
        let (action, input) = translation(spec)?;
        let (code, v) = engine
            .provider("lingarr")?
            .send(
                Method::POST,
                &format!("/api/GuardedTranslation/{action}/preview"),
                &[],
                Some(&input),
            )
            .await?;
        if code != 200 {
            return Err("OpenAI translation unavailable");
        }
        return translation_plan(spec, &v);
    }
    let (action, _) = file_action(spec.op)?;
    let op = match spec.param {
        Some(1) => Op::ProbeMovie,
        Some(2) => Op::ProbeEpisode,
        _ => return Err("missing file type"),
    };
    let resolved = active::resolve_target(
        Spec {
            op,
            target: spec.target,
            param: None,
        },
        engine,
    )
    .await?;
    let input = json!({"action":action,"hash":resolved.evidence["hash"],"file_index":resolved.scope.last(),"path":resolved.evidence["fuse_path"]});
    let (code, v) = engine
        .provider("flodni")?
        .send(
            Method::POST,
            "/api/library/file-action/preview",
            &[],
            Some(&input),
        )
        .await?;
    if code != 200 {
        return Err("file action unavailable");
    }
    file_plan(spec, resolved, input, &v)
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
    let unknown = Outcome::new(State::Unknown, "guarded_submission_unconfirmed");
    if matches!(spec.op, Op::Translate | Op::Retry) {
        let (action, mut input) = translation(spec)?;
        input["fingerprint"] = fresh.evidence["fingerprint"].clone();
        let (code, v) = engine
            .provider("lingarr")?
            .send(
                Method::POST,
                &format!("/api/GuardedTranslation/{action}"),
                &[],
                Some(&input),
            )
            .await?;
        if code == 200
            && v["status"] == "completed"
            && translation_plan(spec, &v)
                .is_ok_and(|p| p.scope == fresh.scope && p.evidence == fresh.evidence)
        {
            return Ok(Outcome::new(State::Verified, "openai_translation_created"));
        }
        return Ok(unknown);
    }
    let (action, status) = file_action(spec.op)?;
    let (code, v) = engine
        .provider("flodni")?
        .send(
            Method::POST,
            &format!("/api/library/file-action/{action}"),
            &[],
            Some(&fresh.evidence),
        )
        .await?;
    if code == 200
        && v["status"] == status
        && v["action"] == action
        && ["hash", "file_index", "path", "preview_id"]
            .iter()
            .all(|k| v[*k] == fresh.evidence[*k])
        && (spec.op != Op::Repair
            || v["replacement_file_index"].as_i64() == fresh.scope.last().copied())
    {
        return Ok(match spec.op {
            Op::Warm => Outcome::new(State::Accepted, "warmup_queued"),
            Op::Repair => Outcome::new(State::Verified, "mapping_repaired"),
            Op::Evict => Outcome::new(State::Verified, "file_evicted"),
            _ => unknown,
        });
    }
    Ok(unknown)
}
pub(super) async fn verify(_spec: Spec, _engine: &Engine, record: &Record) -> Result<Outcome> {
    // A later cache or subtitle observation cannot identify the original submission.
    Ok(if record.state == State::Accepted {
        Outcome::new(State::Accepted, "warmup_queued")
    } else {
        Outcome::new(State::Unknown, "guarded_submission_unconfirmed")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translation_rejects_changed_identity_and_language() {
        let spec = Spec {
            op: Op::Translate,
            target: 7,
            param: Some(2),
        };
        let mut value = json!({"id":7,"provider":"openai","model":"test-model","mediaType":"Episode","fingerprint":"a".repeat(64),"sourceLanguage":"en","targetLanguage":"hu"});
        let p = translation_plan(spec, &value).unwrap();
        assert_eq!(summary(spec, &p.scope).unwrap()["target_language"], "hu");
        for (k, v) in [
            ("provider", json!("other")),
            ("model", json!(null)),
            ("model", json!("")),
            ("model", json!("test/model")),
            ("id", json!(6)),
            ("mediaType", json!("Movie")),
            ("targetLanguage", json!("en")),
            ("sourceLanguage", json!("../")),
            ("fingerprint", json!("bad")),
        ] {
            let mut copy = value.clone();
            copy[k] = v;
            assert!(translation_plan(spec, &copy).is_err());
        }
        value["sourceLanguage"] = json!("eng");
        assert!(translation_plan(spec, &value).is_ok());
    }
    #[test]
    fn eviction_bindings_are_exact() {
        let spec = Spec {
            op: Op::Evict,
            target: 7,
            param: Some(1),
        };
        let input = json!({"action":"evict-cache","file_index":2,"path":"movies/example.mkv","hash":"b".repeat(40)});
        let mut v = input.clone();
        v["eligible"] = json!(true);
        v["size"] = json!(90);
        v["preview_id"] = json!("c".repeat(64));
        let resolve = || Prepared {
            scope: vec![3, 4, 2],
            evidence: json!({"size":90}),
        };
        assert!(file_plan(spec, resolve(), input.clone(), &v).is_ok());
        for key in [
            "path",
            "hash",
            "action",
            "file_index",
            "preview_id",
            "size",
            "eligible",
        ] {
            let mut copy = v.clone();
            copy[key] = Value::Null;
            assert!(file_plan(spec, resolve(), input.clone(), &copy).is_err());
        }
    }
}
