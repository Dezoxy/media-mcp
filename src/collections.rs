use crate::{
    metrics::{Source, count, sample},
    probe::Registry,
    safe::number,
};
use serde_json::{Value, json};

const AGE: &str =
    r#"min(time() - container_last_seen{container_label_com_docker_compose_service="kometa"})"#;
const CLOUD_AGE: &str = r#"min(time() - container_last_seen{job="cadvisor",instance="pilot",container_label_com_docker_compose_service="kometa"})"#;
const START: &str = r#"sum(count_over_time({compose_service="kometa"} |~ "Starting ([0-9]{1,2}:[0-9]{2} )?Run" [24h]))"#;
const FINISH: &str = r#"sum(count_over_time({compose_service="kometa"} |~ "Finished ([0-9]{1,2}:[0-9]{2} )?Run" [24h]))"#;

async fn collection_count(registry: &Registry) -> Result<Option<u64>, &'static str> {
    let response = registry
        .read(
            "plex",
            "/library/all",
            &[
                ("type", "18"),
                ("X-Plex-Container-Start", "0"),
                ("X-Plex-Container-Size", "10"),
            ],
        )
        .await?;
    let container = &response["MediaContainer"];
    let total = container
        .get("totalSize")
        .map(|v| number(v).ok_or("invalid_response"))
        .transpose()?;
    let size = number(&container["size"]).ok_or("invalid_response")?;
    let rows = match &container["Metadata"] {
        Value::Array(rows) => rows.as_slice(),
        Value::Null if size == 0 => &[],
        _ => return Err("invalid_response"),
    };
    if size != rows.len() as u64
        || size > 10
        || total.is_some_and(|n| n < size || (size == 0 && n > 0))
        || container
            .get("offset")
            .is_some_and(|v| number(v) != Some(0))
        || rows.iter().any(|row| row["type"] != "collection")
    {
        return Err("invalid_response");
    }
    // An empty first page establishes a zero count. A nonempty page
    // without totalSize cannot establish the total across all pages.
    Ok(total.or_else(|| (size == 0).then_some(0)))
}

fn status<T>(reading: &Result<Option<T>, &'static str>) -> &'static str {
    match reading {
        Ok(Some(_)) => "ok",
        Ok(None) => "no_data",
        Err("disabled") => "disabled",
        Err(_) => "unavailable",
    }
}

pub async fn kometa(registry: &Registry) -> Result<Value, &'static str> {
    let age = if registry.cloud_prometheus().is_some() {
        CLOUD_AGE
    } else {
        AGE
    };
    let (age, starts, finishes, collections) = tokio::join!(
        sample(registry, Source::Prometheus, age),
        sample(registry, Source::Loki, START),
        sample(registry, Source::Loki, FINISH),
        collection_count(registry),
    );
    let (starts, finishes) = (count(starts), count(finishes));
    let prometheus = status(&age);
    let loki = match (status(&starts), status(&finishes)) {
        (a, b) if a == b => a,
        ("ok", _) | (_, "ok") => "partial",
        _ => "unavailable",
    };
    let plex = status(&collections);
    let partial = [prometheus, loki, plex].iter().any(|s| *s != "ok");
    Ok(json!({
        "partial": partial,
        "prometheus": {"status": prometheus, "container_age_seconds": age.ok().flatten()},
        "loki": {"status": loki, "starts_24h": starts.ok().flatten(), "finishes_24h": finishes.ok().flatten()},
        "plex": {"status": plex, "collections": collections.ok().flatten()},
    }))
}
