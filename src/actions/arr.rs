use super::{
    Result, Spec,
    client::Provider,
    engine::Engine,
    journal::{Record, State},
    operation::{Outcome, Prepared},
};
use reqwest::Method;
use serde_json::{Value, json};

fn number(value: &Value, key: &str, min: i64) -> Result<i64> {
    value[key]
        .as_i64()
        .filter(|n| (min..=i32::MAX as i64).contains(n))
        .ok_or("missing numeric evidence")
}

async fn episode(spec: Spec, provider: &Provider) -> Result<Vec<i64>> {
    let item = provider
        .get(&format!("/api/v3/episode/{}", spec.target), &[])
        .await?;
    if number(&item, "id", 1)? != spec.target {
        return Err("episode identity mismatch");
    }
    Ok(vec![
        number(&item, "seriesId", 1)?,
        number(&item, "seasonNumber", 0)?,
        number(&item, "episodeNumber", 0)?,
        i64::from(
            item["monitored"]
                .as_bool()
                .ok_or("unknown monitoring state")?,
        ),
    ])
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    let scope = episode(spec, engine.provider(spec.op.provider())?).await?;
    if scope.last().copied() == spec.param {
        return Err("already in requested state");
    }
    Ok(Prepared {
        scope,
        evidence: Value::Null,
    })
}

async fn check(spec: Spec, provider: &Provider, record: &Record) -> Result<Outcome> {
    let observed = episode(spec, provider).await?;
    if observed.get(..3) == record.scope.get(..3) && observed.last().copied() == spec.param {
        Ok(Outcome::new(State::Verified, "monitoring_observed"))
    } else {
        Ok(Outcome::new(record.state, "monitoring_unconfirmed"))
    }
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, _fresh: Prepared) -> Result<Outcome> {
    let provider = engine.provider(spec.op.provider())?;
    let payload = json!({"episodeIds":[spec.target],"monitored":spec.param==Some(1)});
    let response = provider
        .request(Method::PUT, "/api/v3/episode/monitor", &[], Some(&payload))
        .await?;
    if response.status() != 202 {
        return Err("submission unconfirmed");
    }
    Ok(Outcome::new(State::Accepted, "monitoring_accepted"))
}

pub(super) async fn verify(spec: Spec, engine: &Engine, record: &Record) -> Result<Outcome> {
    check(spec, engine.provider(spec.op.provider())?, record).await
}
