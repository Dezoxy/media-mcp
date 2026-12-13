//! Native Wizarr v2026.12.0. Only the creation receipt may deliver a link.
//! The invitation list exposes a legacy field, not the library association.
use super::{
    Op, Result, Spec,
    client::Provider,
    engine::{Engine, now},
    journal::State,
    operation::{Outcome, Prepared},
};
use reqwest::Method;
use serde_json::{Value, json};

const INVITES: &str = "/api/invitations";

fn rows<'a>(response: &'a Value, key: &str) -> Result<&'a [Value]> {
    let list = response[key].as_array().ok_or("missing Wizarr list")?;
    if response["count"] != list.len()
        || list
            .iter()
            .any(|r| !r["id"].as_i64().is_some_and(|id| id > 0))
    {
        return Err("incomplete Wizarr list");
    }
    Ok(list)
}

fn selected(list: &[Value], id: i64) -> Result<&Value> {
    let mut found = list.iter().filter(|r| r["id"] == id);
    match (found.next(), found.next()) {
        (Some(row), None) => Ok(row),
        _ => Err("missing or ambiguous Wizarr selection"),
    }
}

fn text<'a>(row: &'a Value, key: &str) -> Result<&'a str> {
    row[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 512)
        .ok_or("invalid Wizarr evidence")
}

async fn selection(provider: &Provider, server: i64, library: i64) -> Result<Value> {
    let servers = provider.get("/api/servers", &[]).await?;
    let servers = rows(&servers, "servers")?;
    let s = selected(servers, server)?;
    let name = text(s, "name")?;
    if s["verified"] != true
        || s["server_type"] != "plex"
        || servers.iter().filter(|r| r["name"] == name).count() != 1
    {
        return Err("expected one verified Plex server");
    }
    let libraries = provider.get("/api/libraries", &[]).await?;
    let libraries = rows(&libraries, "libraries")?;
    let l = selected(libraries, library)?;
    let title = text(l, "name")?;
    let external = text(l, "external_id")?;
    if l["enabled"] != true
        || l["server_id"] != server
        || l["server_name"] != name
        || libraries.iter().any(|r| {
            r["id"] != library
                && r["server_id"] == server
                && (r["name"] == title || r["external_id"] == external)
        })
    {
        return Err("expected one enabled Plex library");
    }
    Ok(json!({"server":name,"url":text(s,"server_url")?,"library":title,"external":external}))
}

fn timestamp(row: &Value, key: &str) -> Result<i64> {
    let raw = text(row, key)?;
    // Native SQLite timestamps are UTC without an offset.
    raw.parse::<jiff::Timestamp>()
        .or_else(|_| format!("{raw}Z").parse())
        .map(|t| t.as_second())
        .map_err(|_| "invalid Wizarr timestamp")
}

fn pending(list: &Value, id: i64) -> Result<&Value> {
    let row = selected(rows(list, "invitations")?, id)?;
    text(row, "code")?;
    if row["status"] != "pending"
        || row.get("used_at") != Some(&Value::Null)
        || row.get("used_by") != Some(&Value::Null)
        || row["unlimited"] != false
        || timestamp(row, "expires")? <= now()?
    {
        return Err("expected an unused single-use invitation");
    }
    Ok(row)
}

pub(super) fn summary(spec: Spec, scope: &[i64]) -> Result<Value> {
    match (spec.op, scope) {
        (Op::WizCreate, [server, library])
            if spec.target == *server && spec.param == Some(*library) =>
        {
            Ok(
                json!({"server_id":server,"library_id":library,"single_use":true,"redemption_hours":24,
                "admin":false,"saved_library_scope":"unverified"}),
            )
        }
        (Op::WizRevoke, [id]) if spec.target == *id => {
            Ok(json!({"invitation_id":id,"unused_only":true}))
        }
        _ => Err("invalid Wizarr scope"),
    }
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    let p = engine.provider("wizarr")?;
    match (spec.op, spec.param) {
        (Op::WizCreate, Some(lib)) => Ok(Prepared {
            scope: vec![spec.target, lib],
            evidence: selection(p, spec.target, lib).await?,
        }),
        (Op::WizRevoke, None) => {
            let list = p.get(INVITES, &[]).await?;
            Ok(Prepared {
                scope: vec![spec.target],
                evidence: pending(&list, spec.target)?.clone(),
            })
        }
        _ => Err("invalid Wizarr action"),
    }
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
    let p = engine.provider("wizarr")?;
    if spec.op == Op::WizRevoke {
        let path = format!("{INVITES}/{}", spec.target);
        let (status, _) = p.send(Method::DELETE, &path, &[], None).await?;
        if status == 200 {
            let list = p.get(INVITES, &[]).await?;
            if !rows(&list, "invitations")?
                .iter()
                .any(|r| r["id"] == spec.target)
            {
                return Ok(Outcome::new(State::Verified, "invitation_removed"));
            }
        }
        return Err("unconfirmed invitation removal");
    }
    let (Op::WizCreate, Some(lib)) = (spec.op, spec.param) else {
        return Err("invalid invitation");
    };
    let origin = p
        .invitation_origin
        .as_deref()
        .ok_or("missing invitation origin")?;
    let body = json!({"server_ids":[spec.target],"library_ids":[lib],"expires_in_days":1,
        "unlimited":false,"allow_downloads":false,"allow_live_tv":false,"allow_mobile_uploads":false});
    let (status, response) = p.send(Method::POST, INVITES, &[], Some(&body)).await?;
    if status != 201 {
        return Err("unconfirmed invitation creation");
    }
    let receipt = &response["invitation"];
    let id = receipt["id"]
        .as_i64()
        .filter(|n| (1..=i64::from(i32::MAX)).contains(n))
        .ok_or("invalid invitation ID")?;
    let code = text(receipt, "code")?;
    if code.len() != 10
        || !code
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        || receipt["url"] != format!("/j/{code}")
        || receipt["unlimited"] != false
        || receipt["server_names"] != json!([fresh.evidence["server"]])
    {
        return Err("unexpected invitation receipt");
    }
    let list = p.get(INVITES, &[]).await?;
    let row = pending(&list, id)?;
    let created = timestamp(row, "created")?;
    let expires = timestamp(row, "expires")?;
    if created.abs_diff(now()?) > 60
        || expires - created != 86400
        || expires != timestamp(receipt, "expires")?
        || row["code"] != code
        || row["url"] != receipt["url"]
        || row["server_names"] != receipt["server_names"]
        || !(row["specific_libraries"] == json!([]) || row["specific_libraries"] == json!([lib]))
        || selection(p, spec.target, lib).await? != fresh.evidence
    {
        return Err("unconfirmed invitation state");
    }
    let mut result = Outcome::new(
        State::Verified,
        "invitation_created_library_scope_unverified",
    );
    result.job = Some(id);
    result.delivery = Some(
        json!({"invitation_url":format!("{origin}/j/{code}"),"expires_at":expires,
        "saved_library_scope":"unverified"}),
    );
    Ok(result)
}
