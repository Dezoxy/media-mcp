use super::{
    Result, Spec,
    client::Provider,
    engine::Engine,
    journal::{Record, State},
    operation::{Op, Outcome, Prepared},
};
use reqwest::Method;
use serde_json::{Value, json};

const COMMAND: &str = "/api/v3/command";

fn number(value: &Value, key: &str, min: i64) -> Result<i64> {
    value[key]
        .as_i64()
        .filter(|n| (min..=i32::MAX as i64).contains(n))
        .ok_or("missing numeric evidence")
}

fn media_identity(op: Op) -> Result<(&'static str, &'static str)> {
    Ok(match op {
        Op::EpisodeMonitor => ("episode", "seriesId"),
        Op::SeriesMonitor | Op::SeriesRefresh => ("series", "tvdbId"),
        Op::MovieMonitor | Op::MovieRefresh => ("movie", "tmdbId"),
        _ => return Err("invalid monitoring or refresh operation"),
    })
}

async fn item(spec: Spec, provider: &Provider) -> Result<Value> {
    let (resource, _) = media_identity(spec.op)?;
    let item = provider
        .get(&format!("/api/v3/{resource}/{}", spec.target), &[])
        .await?;
    if number(&item, "id", 1)? != spec.target {
        return Err("target identity mismatch");
    }
    Ok(item)
}

fn refresh_command(op: Op) -> Option<(&'static str, &'static str)> {
    match op {
        Op::SeriesRefresh => Some(("RefreshSeries", "seriesIds")),
        Op::MovieRefresh => Some(("RefreshMovie", "movieIds")),
        _ => None,
    }
}

async fn scope(spec: Spec, provider: &Provider) -> Result<Vec<i64>> {
    let item = item(spec, provider).await?;
    let (_, identity_key) = media_identity(spec.op)?;
    let mut scope = vec![number(&item, identity_key, 1)?];
    if spec.op == Op::EpisodeMonitor {
        scope.push(number(&item, "seasonNumber", 0)?);
        scope.push(number(&item, "episodeNumber", 0)?);
    }
    if refresh_command(spec.op).is_none() {
        scope.push(i64::from(
            item["monitored"]
                .as_bool()
                .ok_or("unknown monitoring state")?,
        ));
    }
    Ok(scope)
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    let scope = scope(spec, engine.provider(spec.op.provider())?).await?;
    if refresh_command(spec.op).is_none() && scope.last().copied() == spec.param {
        return Err("already in requested state");
    }
    Ok(Prepared {
        scope,
        evidence: Value::Null,
    })
}

async fn check_monitor(
    spec: Spec,
    provider: &Provider,
    prior: &[i64],
    unconfirmed: State,
) -> Outcome {
    let confirmed = scope(spec, provider).await.is_ok_and(|observed| {
        observed.split_last().zip(prior.split_last()).is_some_and(
            |((flag, identity), (_, prior_identity))| {
                identity == prior_identity && Some(*flag) == spec.param
            },
        )
    });
    if confirmed {
        Outcome::new(State::Verified, "monitoring_observed")
    } else {
        Outcome::new(unconfirmed, "monitoring_unconfirmed")
    }
}

fn command_id(response: &Value, name: &str, field: &str, target: i64) -> Result<i64> {
    let id = number(response, "id", 1)?;
    if response["name"].as_str() != Some(name) || response["body"][field] != json!([target]) {
        return Err("refresh command identity mismatch");
    }
    Ok(id)
}

// A completed job can have an unsuccessful result. A successful result
// still requires a separate identity read from the media endpoint.
fn command_state(response: &Value) -> (State, &'static str) {
    match (response["status"].as_str(), response["result"].as_str()) {
        (Some("queued"), _) => (State::Accepted, "refresh_queued"),
        (Some("started"), _) => (State::Running, "refresh_running"),
        (Some("completed"), Some("successful")) => (State::Verified, "refresh_completed"),
        (Some("completed"), Some("unsuccessful"))
        | (Some("failed" | "aborted" | "cancelled" | "orphaned"), _) => {
            (State::Failed, "refresh_failed")
        }
        _ => (State::Unknown, "refresh_unconfirmed"),
    }
}

fn job_outcome(state: State, job: i64, note: &'static str) -> Outcome {
    Outcome {
        delivery: None,
        state,
        job: Some(job),
        job_started_at: None,
        note,
    }
}

async fn submit_refresh(
    spec: Spec,
    provider: &Provider,
    name: &str,
    field: &str,
) -> Result<Outcome> {
    let payload = json!({"name":name,(field):[spec.target]});
    let (status, response) = provider
        .send(Method::POST, COMMAND, &[], Some(&payload))
        .await?;
    if status != 201 {
        return Err("refresh submission unconfirmed");
    }
    let job = command_id(&response, name, field, spec.target)?;
    let (state, note) = command_state(&response);
    Ok(match state {
        State::Accepted | State::Running => job_outcome(state, job, note),
        _ => job_outcome(State::Accepted, job, "refresh_acknowledged"),
    })
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, _fresh: Prepared) -> Result<Outcome> {
    let provider = engine.provider(spec.op.provider())?;
    if let Some((name, field)) = refresh_command(spec.op) {
        return submit_refresh(spec, provider, name, field).await;
    }

    let (route, field, expected_status) = match spec.op {
        Op::EpisodeMonitor => ("/api/v3/episode/monitor", "episodeIds", 202),
        Op::SeriesMonitor => ("/api/v3/series/editor", "seriesIds", 202),
        Op::MovieMonitor => ("/api/v3/movie/editor", "movieIds", 200),
        _ => return Err("invalid monitoring operation"),
    };
    let monitored = match spec.param {
        Some(0) => false,
        Some(1) => true,
        _ => return Err("invalid monitoring state"),
    };
    let payload = json!({(field):[spec.target],"monitored":monitored});
    let response = provider
        .request(Method::PUT, route, &[], Some(&payload))
        .await?;
    if response.status() != expected_status {
        return Err("submission unconfirmed");
    }
    Ok(Outcome::new(State::Accepted, "monitoring_accepted"))
}

pub(super) async fn verify(spec: Spec, engine: &Engine, record: &Record) -> Result<Outcome> {
    let provider = engine.provider(spec.op.provider())?;
    let Some((name, field)) = refresh_command(spec.op) else {
        return Ok(check_monitor(spec, provider, &record.scope, record.state).await);
    };
    let Some(job) = record.job else {
        return Ok(Outcome::new(State::Unknown, "refresh_job_unconfirmed"));
    };
    // A failed poll says nothing about the progress already observed.
    let response = provider
        .get(&format!("{COMMAND}/{job}"), &[])
        .await
        .map_err(|_| "refresh status unavailable, check the journal and poll again")?;
    if command_id(&response, name, field, spec.target).ok() != Some(job) {
        return Ok(job_outcome(State::Unknown, job, "refresh_job_unconfirmed"));
    }

    let (state, note) = command_state(&response);
    if state == State::Accepted && record.state == State::Running {
        return Ok(job_outcome(State::Unknown, job, "refresh_status_regressed"));
    }
    if state != State::Verified {
        return Ok(job_outcome(state, job, note));
    }

    Ok(match scope(spec, provider).await {
        Ok(observed) if observed == record.scope => job_outcome(state, job, note),
        Ok(_) => job_outcome(State::Unknown, job, "refresh_provider_id_changed"),
        Err(_) => job_outcome(State::Unknown, job, "refresh_target_unconfirmed"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_command_requires_exact_job_name_and_single_target() {
        for (op, name, field) in [
            (Op::SeriesRefresh, "RefreshSeries", "seriesIds"),
            (Op::MovieRefresh, "RefreshMovie", "movieIds"),
        ] {
            assert_eq!(refresh_command(op), Some((name, field)));
            let command = json!({"id":4,"name":name,"body":{(field):[10]}});
            assert_eq!(command_id(&command, name, field, 10), Ok(4));
            assert!(command_id(&command, "SeriesSearch", field, 10).is_err());
            assert!(command_id(&command, name, field, 11).is_err());

            for scope in [json!([]), json!([10, 11]), json!(["10"]), json!(10)] {
                let mut invalid = command.clone();
                invalid["body"][field] = scope;
                assert!(command_id(&invalid, name, field, 10).is_err());
            }

            let mut invalid = command;
            invalid["id"] = json!(0);
            assert!(command_id(&invalid, name, field, 10).is_err());
        }
    }

    #[test]
    fn refresh_outcomes_require_successful_result_on_completion() {
        for (status, result, expected) in [
            ("queued", "unknown", State::Accepted),
            ("started", "unknown", State::Running),
            ("completed", "successful", State::Verified),
            ("completed", "unsuccessful", State::Failed),
            ("completed", "unknown", State::Unknown),
            ("failed", "unsuccessful", State::Failed),
            ("aborted", "unknown", State::Failed),
            ("cancelled", "unknown", State::Failed),
            ("orphaned", "unknown", State::Failed),
            ("other", "successful", State::Unknown),
        ] {
            assert!(command_state(&json!({"status":status,"result":result})).0 == expected);
        }
        assert!(command_state(&json!({"status":"completed"})).0 == State::Unknown);
    }
}
