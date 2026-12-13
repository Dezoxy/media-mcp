use super::{
    Result, Spec,
    client::Provider,
    engine::Engine,
    journal::{Record, State},
    operation::{Op, Outcome, Prepared},
};
use reqwest::Method;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const REQUESTS: &str = "/api/TranslationRequest";
const LIST: &str = "/api/TranslationRequest/requests";
const CANCEL: &str = "/api/TranslationRequest/cancel";

fn text<'a>(item: &'a Value, key: &str, limit: usize) -> Result<&'a str> {
    item[key]
        .as_str()
        .filter(|text| !text.trim().is_empty() && text.len() <= limit)
        .ok_or("missing translation request evidence")
}

fn identity(item: &Value, target: i64) -> Result<Vec<i64>> {
    if item["id"].as_i64() != Some(target) {
        return Err("translation request identity mismatch");
    }
    let media = item["mediaId"]
        .as_i64()
        .filter(|id| (1..=i32::MAX.into()).contains(id))
        .ok_or("missing translation media identity")?;
    let kind = match item["mediaType"].as_str() {
        Some("Movie") => 0,
        Some("Episode") => 1,
        _ => return Err("unsupported translation media type"),
    };
    let job = text(item, "jobId", 20)?;
    if !job.bytes().all(|byte| byte.is_ascii_digit()) || !job.parse::<i64>().is_ok_and(|id| id > 0)
    {
        return Err("missing background translation job identity");
    }
    let created = text(item, "createdAt", 64)?;
    if created.parse::<jiff::Timestamp>().is_err() {
        return Err("invalid translation creation time");
    }

    // Persist only opaque numeric identity evidence, never job metadata or file paths.
    let stable = [
        job,
        created,
        text(item, "title", 512)?,
        text(item, "sourceLanguage", 64)?,
        text(item, "targetLanguage", 64)?,
        text(item, "subtitleToTranslate", 4096)?,
    ];
    let encoded = serde_json::to_vec(&stable).map_err(|_| "invalid translation job evidence")?;
    let digest = Sha256::digest(encoded);
    let mut scope = vec![media, kind];
    scope.extend(
        digest[..16]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|part| i64::from(u32::from_be_bytes(*part))),
    );
    Ok(scope)
}

fn evidence<'a>(
    list: &'a Value,
    detail: &'a Value,
    target: i64,
    status: &str,
) -> Result<(Vec<i64>, &'a Value)> {
    let rows = list["items"]
        .as_array()
        .filter(|rows| rows.len() <= 50)
        .ok_or("translation request list unavailable")?;
    let mut matching = rows.iter().filter(|row| row["id"].as_i64() == Some(target));
    let row = matching.next().ok_or("translation request was not found")?;
    if matching.next().is_some() || row["jobType"].as_str() != Some("Translation") {
        return Err("translation request type is not eligible");
    }
    let scope = identity(detail, target)?;
    // Lingarr omits null fields on the wire. Status must still be explicit on both reads.
    if identity(row, target)? != scope
        || [row, detail].iter().any(|item| {
            item["status"].as_str() != Some(status)
                || !item["translatedSubtitle"].is_null()
                || (status == "Pending" && !item["completedAt"].is_null())
        })
    {
        return Err("translation request identity or status is unconfirmed");
    }
    Ok((scope, row))
}

async fn observe(provider: &Provider, target: i64) -> Result<(Value, Value)> {
    let list = provider
        .get(
            LIST,
            &[
                ("orderBy", "CreatedAt".to_owned()),
                ("ascending", "true".to_owned()),
                ("pageNumber", "1".to_owned()),
                ("pageSize", "50".to_owned()),
            ],
        )
        .await?;
    let detail = provider.get(&format!("{REQUESTS}/{target}"), &[]).await?;
    Ok((list, detail))
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    if spec.op != Op::CancelTranslation || spec.param.is_some() {
        return Err("invalid translation cancellation");
    }
    let (list, detail) = observe(engine.provider("lingarr")?, spec.target).await?;
    let (scope, row) = evidence(&list, &detail, spec.target, "Pending")?;
    Ok(Prepared {
        scope,
        evidence: json!({
            "id":spec.target,
            "title":row["title"],
            "sourceLanguage":row["sourceLanguage"],
            "targetLanguage":row["targetLanguage"],
            "mediaType":row["mediaType"],
            "status":"Pending"
        }),
    })
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
    if spec.op != Op::CancelTranslation || fresh.evidence["id"].as_i64() != Some(spec.target) {
        return Err("invalid translation cancellation");
    }
    // A successful response may be plain text. Its body cannot prove that the worker stopped.
    let response = engine
        .provider("lingarr")?
        .request(Method::POST, CANCEL, &[], Some(&fresh.evidence))
        .await?;
    if response.status() != 200 {
        return Err("translation cancellation submission unconfirmed");
    }
    Ok(Outcome::new(
        State::Accepted,
        "translation_cancel_acknowledged",
    ))
}

pub(super) async fn verify(spec: Spec, engine: &Engine, record: &Record) -> Result<Outcome> {
    if spec.op != Op::CancelTranslation {
        return Err("invalid translation cancellation");
    }
    let (list, detail) = observe(engine.provider("lingarr")?, spec.target).await?;
    if evidence(&list, &detail, spec.target, "Cancelled")
        .is_ok_and(|(scope, _)| scope == record.scope)
    {
        Ok(Outcome::new(
            State::Verified,
            "translation_cancelled_status_observed",
        ))
    } else {
        Ok(Outcome::new(
            record.state,
            "translation_cancellation_unconfirmed",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending() -> Value {
        json!({
            "id":8,"mediaId":5,"mediaType":"Movie","status":"Pending","jobId":"22",
            "createdAt":"2026-12-13T10:00:00+00:00","title":"Fixture",
            "sourceLanguage":"en","targetLanguage":"hu","subtitleToTranslate":"/fixture.en.srt",
            "translatedSubtitle":null,"completedAt":null,"jobType":"Translation"
        })
    }

    #[test]
    fn cancellation_requires_exact_pending_file_translation() {
        let detail = pending();
        let list = json!({"items":[detail.clone()]});
        let (scope, _) = evidence(&list, &detail, 8, "Pending").unwrap();
        assert_eq!(&scope[..2], &[5, 0]);
        assert_eq!(scope.len(), 6);
        for (field, invalid) in [
            ("id", json!(9)),
            ("jobType", json!("Proofread")),
            ("status", json!("InProgress")),
            ("mediaType", json!("Series")),
            ("jobId", Value::Null),
            ("jobId", json!("0")),
            ("createdAt", json!("today")),
            ("subtitleToTranslate", Value::Null),
            ("translatedSubtitle", json!("/out.srt")),
        ] {
            let mut row = pending();
            row[field] = invalid;
            assert!(evidence(&json!({"items":[row]}), &detail, 8, "Pending").is_err());
        }
        assert!(
            evidence(
                &json!({"items":[detail.clone(),detail.clone()]}),
                &detail,
                8,
                "Pending"
            )
            .is_err()
        );
    }

    #[test]
    fn cancellation_observation_keeps_identity_and_requires_no_output() {
        let mut detail = pending();
        let approved = identity(&detail, 8).unwrap();
        detail["status"] = json!("Cancelled");
        detail["completedAt"] = json!("2026-12-13T10:00:01+00:00");
        let list = json!({"items":[detail.clone()]});
        assert_eq!(
            evidence(&list, &detail, 8, "Cancelled").unwrap().0,
            approved
        );

        detail["targetLanguage"] = json!("de");
        let list = json!({"items":[detail.clone()]});
        assert_ne!(
            evidence(&list, &detail, 8, "Cancelled").unwrap().0,
            approved
        );

        detail["translatedSubtitle"] = json!("/out.srt");
        assert!(evidence(&json!({"items":[detail.clone()]}), &detail, 8, "Cancelled").is_err());
    }
}
