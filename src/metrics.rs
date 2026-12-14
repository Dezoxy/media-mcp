//! Fixed queries only. Never return metric labels, log messages or raw query errors.
use crate::probe::{CLOUD_PROMETHEUS_QUERY, Registry};
use serde_json::Value;

pub type Sample = Result<Option<f64>, &'static str>;
const INVALID: &str = "invalid_response";

#[derive(Clone, Copy)]
pub enum Source {
    Prometheus,
    Loki,
}

pub async fn sample(registry: &Registry, source: Source, query: &str) -> Sample {
    let (name, path) = match source {
        Source::Prometheus if registry.cloud_prometheus().is_some() => {
            ("prometheus", CLOUD_PROMETHEUS_QUERY)
        }
        Source::Prometheus => ("prometheus", "/api/v1/query"),
        Source::Loki => ("loki", "/loki/api/v1/query"),
    };
    let response = registry.read(name, path, &[("query", query)]).await?;
    extract(&response)
}

pub fn vector(response: &Value) -> Result<&[Value], &'static str> {
    let data = &response["data"];
    if response["status"] != "success" || data["resultType"] != "vector" {
        return Err(INVALID);
    }
    data["result"].as_array().map(Vec::as_slice).ok_or(INVALID)
}

pub fn extract(response: &Value) -> Sample {
    let row = match vector(response)? {
        [] => return Ok(None),
        [row] => row,
        _ => return Err(INVALID),
    };
    number(row).map(Some)
}

pub fn number(row: &Value) -> Result<f64, &'static str> {
    let [timestamp, value] = row["value"].as_array().ok_or(INVALID)?.as_slice() else {
        return Err(INVALID);
    };
    let value = value
        .as_str()
        .ok_or(INVALID)?
        .parse::<f64>()
        .map_err(|_| INVALID)?;
    if !timestamp.is_number() || !value.is_finite() || value < 0.0 {
        return Err(INVALID);
    }
    Ok(value)
}

pub fn unsigned(value: f64) -> Result<u64, &'static str> {
    if value.fract() != 0.0 || !(0.0..9_007_199_254_740_992.0).contains(&value) {
        return Err(INVALID);
    }
    Ok(value as u64)
}

pub fn count(sample: Sample) -> Result<Option<u64>, &'static str> {
    sample?.map(unsigned).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_single_nonnegative_numeric_sample_is_accepted() {
        let response =
            |rows| json!({"status":"success","data":{"resultType":"vector","result":rows}});
        let row = json!({"value":[1,"0"]});
        assert_eq!(extract(&response(json!([]))), Ok(None));
        assert_eq!(extract(&response(json!([row]))), Ok(Some(0.0)));
        assert_eq!(extract(&response(json!([row, row]))), Err(INVALID));
        for value in ["NaN", "+Inf", "-Inf", "-1", "1e320", "private"] {
            assert_eq!(
                extract(&response(json!([{"value":[1,value]}]))),
                Err(INVALID)
            );
        }
        assert_eq!(
            extract(&json!({"status":"error","error":"private"})),
            Err(INVALID)
        );
        assert_eq!(count(Ok(Some(0.0))), Ok(Some(0)));
        assert_eq!(count(Ok(Some(1.25))), Err(INVALID));
        assert_eq!(count(Ok(Some(f64::MAX))), Err(INVALID));
    }
}
