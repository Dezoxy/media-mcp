//! Native Bazarr accepts an asynchronous translation without returning a job ID.
//! Observe the requested track separately and never guess a queue ID.
use super::{
    Op, Result, Spec,
    engine::Engine,
    journal::{Record, State},
    operation::{Outcome, Prepared},
};
use reqwest::Method;
use serde_json::{Value, json};
use std::path::Path;

fn kind(spec: Spec) -> Result<&'static str> {
    match spec.param {
        Some(1) => Ok("movie"),
        Some(2) => Ok("episode"),
        _ => Err("invalid Bazarr media type"),
    }
}

pub(super) fn summary(spec: Spec, scope: &[i64]) -> Result<Value> {
    // Historical direct Lingarr plans use a different scope and binding.
    // They remain inspectable but cannot match a new Bazarr preflight.
    if let [media @ (1 | 2), source, target] = scope {
        return Ok(json!({
            "media_type": if *media == 1 { "movie" } else { "episode" },
            "source_language": super::guarded::decode(*source)?,
            "target_language": super::guarded::decode(*target)?,
            "provider": "openai", "per_job_cost_cap": false, "overwrite": false
        }));
    }
    if scope != [spec.param.unwrap_or_default()] {
        return Err("invalid translation scope");
    }
    Ok(
        json!({"media_type":kind(spec)?,"source_language":"en","target_language":"hu",
        "provider":"bazarr","per_job_cost_cap":false,"overwrite_protection":"preflight_only",
        "retry":spec.op==Op::Retry}),
    )
}

fn sidecar<'a>(stem: &Path, track: &'a Value) -> Result<&'a str> {
    let file = track["path"]
        .as_str()
        .filter(|s| s.len() <= 4096 && !s.contains('\0'))
        .ok_or("missing subtitle path")?;
    let path = Path::new(file);
    if path.parent() != stem.parent()
        || !path
            .file_stem()
            .and_then(|s| s.to_str())
            .zip(stem.file_name().and_then(|s| s.to_str()))
            .is_some_and(|(name, base)| {
                name.strip_prefix(base)
                    .is_some_and(|tag| tag.starts_with('.') && tag.len() > 1)
            })
    {
        return Err("ambiguous subtitle destination");
    }
    Ok(file)
}

async fn inspect(spec: Spec, engine: &Engine, checking: bool) -> Result<(Prepared, bool)> {
    let (path, key, field) = match kind(spec)? {
        "movie" => ("/api/movies", "radarrid[]", "radarrId"),
        _ => ("/api/episodes", "episodeid[]", "sonarrEpisodeId"),
    };
    let v = engine
        .provider("bazarr")?
        .get(path, &[(key, spec.target.to_string())])
        .await?;
    let Some([item]) = v["data"].as_array().map(Vec::as_slice) else {
        return Err("ambiguous Bazarr selection");
    };
    let video = item["path"]
        .as_str()
        .filter(|s| {
            s.len() <= 4096
                && s.starts_with('/')
                && !s.contains('\0')
                && !s.split('/').any(|p| matches!(p, "." | ".."))
        })
        .ok_or("invalid video path")?;
    if item[field] != spec.target {
        return Err("Bazarr item changed");
    }
    let stem = Path::new(video).with_extension("");
    let tracks = item["subtitles"]
        .as_array()
        .filter(|rows| rows.len() <= 512)
        .ok_or("missing subtitle inventory")?;
    let mut source = None;
    let mut observed = false;
    for track in tracks {
        let lang = track["code2"].as_str().ok_or("unknown subtitle language")?;
        if lang == "hu" && !checking {
            return Err("Hungarian subtitle already indexed");
        }
        if track.get("path") == Some(&Value::Null) {
            continue;
        }
        let file = sidecar(&stem, track)?;
        let ordinary = track["forced"] == false && track["hi"] == false;
        let nonempty = track["file_size"].as_i64().is_some_and(|n| n > 0);
        let suffix = file
            .strip_prefix(stem.to_str().ok_or("invalid media path")?)
            .ok_or("invalid subtitle name")?
            .to_ascii_lowercase();
        if matches!(suffix.as_str(), ".hu.srt" | ".hun.srt") && lang != "hu" {
            return Err("conflicting destination language");
        }
        if lang == "hu" && ordinary && nonempty && matches!(suffix.as_str(), ".hu.srt" | ".hun.srt")
        {
            observed = true;
        }
        if lang != "en" || !ordinary || !matches!(suffix.as_str(), ".en.srt" | ".eng.srt") {
            continue;
        }
        if !nonempty
            || track["id"].as_i64().is_none_or(|n| n <= 0)
            || source.replace(track).is_some()
        {
            return Err("ambiguous English subtitle");
        }
    }
    let source = source.ok_or("missing indexed English SRT")?;
    Ok((
        Prepared {
            scope: vec![spec.param.ok_or("missing media type")?],
            evidence: json!({"video":video,"source":source["path"],"size":source["file_size"],"id":source["id"]}),
        },
        observed,
    ))
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    Ok(inspect(spec, engine, false).await?.0)
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
    let body = json!({"action":"translate","language":"hu","path":fresh.evidence["source"],
        "id":spec.target,"type":kind(spec)?,"forced":"False","hi":"False","original_format":"False"});
    let (status, _) = engine
        .provider("bazarr")?
        .send(Method::PATCH, "/api/subtitles", &[], Some(&body))
        .await?;
    Ok(if status == 204 {
        Outcome::new(State::Accepted, "bazarr_translation_accepted")
    } else {
        Outcome::new(State::Unknown, "translation_unconfirmed")
    })
}

pub(super) async fn verify(spec: Spec, engine: &Engine, record: &Record) -> Result<Outcome> {
    if record.state != State::Accepted || record.scope.len() != 1 {
        return Ok(Outcome::new(State::Unknown, "translation_unconfirmed"));
    }
    let (current, observed) = inspect(spec, engine, true).await?;
    if engine.check_binding(record, &current).is_err() {
        return Ok(Outcome::new(State::Unknown, "translation_target_changed"));
    }
    Ok(if observed {
        Outcome::new(State::Verified, "hungarian_subtitle_indexed")
    } else {
        Outcome::new(State::Accepted, "bazarr_translation_accepted")
    })
}
