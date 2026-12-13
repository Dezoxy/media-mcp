use super::{
    Result, Spec,
    client::Provider,
    engine::Engine,
    journal::{Record, State},
    operation::{Op, Outcome, Prepared},
};
use serde_json::{Value, json};

const MAX_PROVIDERS: usize = 64;
const MAX_CANDIDATES: usize = 10_000;

fn number(value: &Value, key: &str, min: i64) -> Result<i64> {
    value[key]
        .as_i64()
        .filter(|number| (min..=i32::MAX.into()).contains(number))
        .ok_or("missing numeric subtitle evidence")
}

fn single_item<'a>(response: &'a Value, key: &str, target: i64) -> Result<&'a Value> {
    let Some([item]) = response["data"].as_array().map(Vec::as_slice) else {
        return Err("subtitle target is unavailable or ambiguous");
    };
    if number(item, key, 1)? != target {
        return Err("subtitle target identity mismatch");
    }
    Ok(item)
}

pub(super) fn required_text<'a>(value: &'a Value, key: &str, limit: usize) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|text| !text.trim().is_empty() && text.len() <= limit)
        .ok_or("missing subtitle preflight evidence")
}

pub(super) fn provider_evidence(response: &Value) -> Result<Vec<(&str, bool)>> {
    let providers = response["data"]
        .as_array()
        .filter(|entries| (1..=MAX_PROVIDERS).contains(&entries.len()))
        .ok_or("subtitle provider status unavailable")?;
    let mut evidence = Vec::with_capacity(providers.len());
    for provider in providers {
        evidence.push((
            required_text(provider, "name", 128)?,
            required_text(provider, "status", 128)? == "Good",
        ));
    }
    evidence.sort_unstable();
    if evidence.windows(2).any(|pair| pair[0].0 == pair[1].0)
        || !evidence.iter().any(|(_, available)| *available)
    {
        return Err("no reliable subtitle provider is available");
    }
    Ok(evidence)
}

pub(super) async fn target(spec: Spec, provider: &Provider) -> Result<(Prepared, Value)> {
    let (path, query_key, item_key) = match spec.op {
        Op::SubtitleMovie => ("/api/movies", "radarrid[]", "radarrId"),
        Op::SubtitleEpisode => ("/api/episodes", "episodeid[]", "sonarrEpisodeId"),
        _ => return Err("invalid subtitle search"),
    };
    let response = provider
        .get(path, &[(query_key, spec.target.to_string())])
        .await?;
    let item = single_item(&response, item_key, spec.target)?;
    let file = required_text(item, "path", 4096)?;
    let mut scope = Vec::new();
    let identity = match spec.op {
        Op::SubtitleMovie => {
            scope.push(number(item, "profileId", 1)?);
            json!([item["imdbId"], item["title"], item["year"]])
        }
        Op::SubtitleEpisode => {
            let series = number(item, "sonarrSeriesId", 1)?;
            let response = provider
                .get("/api/series", &[("seriesid[]", series.to_string())])
                .await?;
            let parent = single_item(&response, "sonarrSeriesId", series)?;
            scope.extend([
                series,
                number(item, "season", 0)?,
                number(item, "episode", 0)?,
                number(parent, "profileId", 1)?,
            ]);
            json!([number(parent, "tvdbId", 1)?, item["title"]])
        }
        _ => return Err("invalid subtitle search"),
    };
    Ok((
        Prepared {
            scope,
            evidence: json!([file, identity, item["sceneName"]]),
        },
        item["subtitles"].clone(),
    ))
}

async fn prepare_search(spec: Spec, provider: &Provider) -> Result<Prepared> {
    let (mut target, _) = target(spec, provider).await?;
    let providers = provider.get("/api/providers", &[]).await?;
    target.evidence = json!([target.evidence, provider_evidence(&providers)?]);
    Ok(target)
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    match spec.op {
        Op::SubtitleMovie | Op::SubtitleEpisode => {
            prepare_search(spec, engine.provider("bazarr")?).await
        }
        _ => Err("invalid subtitle operation"),
    }
}

fn search_outcome(
    response: &Value,
    spec: Spec,
    fresh: &Prepared,
    cache: Option<&super::download::Candidates>,
) -> Result<Outcome> {
    let candidates = response["data"]
        .as_array()
        .filter(|entries| entries.len() <= MAX_CANDIDATES)
        .ok_or("subtitle search response unconfirmed")?;
    if candidates.iter().any(|entry| {
        required_text(entry, "provider", 128).is_err()
            || required_text(entry, "subtitle", 512).is_err()
            || required_text(entry, "language", 32).is_err()
    }) {
        return Err("subtitle search response unconfirmed");
    }
    let note = if candidates.is_empty() {
        "subtitle_search_no_candidates"
    } else {
        "subtitle_search_candidates_found"
    };
    let mut outcome = Outcome::new(State::Verified, note);
    if let Some(cache) = cache {
        let options = cache.store(spec, fresh, candidates)?;
        if !options.is_empty() {
            outcome.delivery = Some(json!({"candidates":options}));
        }
    }
    Ok(outcome)
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
    let (path, query_key) = match spec.op {
        Op::SubtitleMovie => ("/api/providers/movies", "radarrid"),
        Op::SubtitleEpisode => ("/api/providers/episodes", "episodeid"),
        _ => return Err("invalid subtitle operation"),
    };
    let response = engine
        .provider("bazarr")?
        .get(path, &[(query_key, spec.target.to_string())])
        .await?;
    search_outcome(
        &response,
        spec,
        &fresh,
        engine.allowed(Op::Download).then_some(&engine.candidates),
    )
}

pub(super) async fn verify(spec: Spec, _engine: &Engine, _record: &Record) -> Result<Outcome> {
    match spec.op {
        // A replay would spend quota again and cannot verify the prior search.
        Op::SubtitleMovie | Op::SubtitleEpisode => {
            Ok(Outcome::new(State::Unknown, "subtitle_search_unconfirmed"))
        }
        _ => Err("invalid subtitle operation"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_requires_one_exact_target() {
        for payload in [
            json!({"data":[]}),
            json!({"data":[{"radarrId":9}]}),
            json!({"data":[{"radarrId":"8"}]}),
            json!({"data":[{"radarrId":8},{"radarrId":9}]}),
        ] {
            assert!(single_item(&payload, "radarrId", 8).is_err());
        }
        let payload = json!({"data":[{"radarrId":8,"profileId":5}]});
        let item = single_item(&payload, "radarrId", 8).unwrap();
        assert_eq!(number(item, "profileId", 1), Ok(5));
    }

    #[test]
    fn provider_evidence_requires_a_good_provider_and_is_order_independent() {
        let response =
            json!({"data":[{"name":"b","status":"throttled"},{"name":"a","status":"Good"}]});
        assert_eq!(
            provider_evidence(&response),
            Ok(vec![("a", true), ("b", false)])
        );
        for response in [
            json!({"data":[]}),
            json!({"data":[{"name":"a","status":"throttled"}]}),
            json!({"data":[{"name":"a","status":"Good"},{"name":"a","status":"Good"}]}),
        ] {
            assert!(provider_evidence(&response).is_err());
        }
    }

    #[test]
    fn search_exposes_sanitized_candidates_without_a_job_identifier() {
        let response = json!({"data":[{"provider":"synthetic","subtitle":"private","language":"en",
            "forced":"False","hearing_impaired":"False","original_format":"False","score":93,"url":"private"}]});
        let spec = Spec {
            op: Op::SubtitleMovie,
            target: 8,
            param: None,
        };
        let fresh = Prepared {
            scope: vec![5],
            evidence: json!([
                ["/movie.mkv", ["tt8", "Movie", 2024], null],
                [["synthetic", true]]
            ]),
        };
        let cache = super::super::download::Candidates::default();
        let search = |value: &Value| search_outcome(value, spec, &fresh, Some(&cache));
        let outcome = search(&response).unwrap();
        assert_eq!(outcome.state, State::Verified);
        assert!(outcome.job.is_none());
        assert_eq!(outcome.note, "subtitle_search_candidates_found");
        let delivery = outcome.delivery.unwrap();
        assert_eq!(delivery["candidates"][0]["score"], 93);
        assert_eq!(delivery["candidates"][0]["provider"], "synthetic");
        assert_eq!(delivery["candidates"][0]["language"], "en");
        assert!(delivery["candidates"][0]["candidate_id"].as_i64().unwrap() > 0);
        assert!(!delivery.to_string().contains("private"));
        assert_eq!(
            search(&json!({"data":[]})).unwrap().note,
            "subtitle_search_no_candidates"
        );
        assert!(search(&json!({"data":[{}]})).is_err());
        assert!(search(&json!({"data":null})).is_err());
    }
}
