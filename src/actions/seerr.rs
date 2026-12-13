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

const API: &str = "/api/v1";
const MANAGER: i64 = 1;
const PENDING: i64 = 1;
const APPROVED: i64 = 2;
const DECLINED: i64 = 3;
const HANDOFF_FAILED: i64 = 4;
const COMPLETED: i64 = 5;
const MAX_REQUEST_SEASONS: usize = 123; // 128 journal slots minus five decision identity fields.

// Seerr v3.5.2 server/lib/permissions.ts. Permit only ordinary request grants
// for the creator. Unknown bits and all management and automation grants fail.
const ADMIN: i64 = 2;
const MANAGE_REQUESTS: i64 = 16;
const REQUEST: i64 = 32;
const REQUEST_MOVIE: i64 = 262_144;
const REQUEST_TV: i64 = 524_288;
const CREATOR_PERMISSIONS: i64 = REQUEST | REQUEST_MOVIE | REQUEST_TV;
// Bit zero and bit 29 are unused in the pinned permission enum.
const KNOWN_PERMISSIONS: i64 = ((1 << 29) - 2) | (1 << 30);

#[derive(Clone, Copy, PartialEq, Eq)]
enum MediaType {
    Movie,
    Tv,
}

impl MediaType {
    fn as_str(self) -> &'static str {
        match self {
            Self::Movie => "movie",
            Self::Tv => "tv",
        }
    }

    fn from_response(value: &Value) -> Result<Self> {
        match value.as_str() {
            Some("movie") => Ok(Self::Movie),
            Some("tv") => Ok(Self::Tv),
            _ => Err("unexpected Seerr media type"),
        }
    }

    fn code(self) -> i64 {
        match self {
            Self::Movie => 1,
            Self::Tv => 2,
        }
    }
}

fn number(value: &Value, min: i64) -> Result<i64> {
    value
        .as_i64()
        .filter(|number| (min..=i32::MAX as i64).contains(number))
        .ok_or("missing numeric Seerr evidence")
}

fn array(value: &Value) -> Result<&Vec<Value>> {
    value.as_array().ok_or("missing Seerr list evidence")
}

fn created_media(spec: Spec) -> Result<Option<(MediaType, i64)>> {
    if !(1..=i32::MAX as i64).contains(&spec.target) {
        return Err("invalid Seerr target");
    }
    match (spec.op, spec.param) {
        (Op::RequestMovie, None) => Ok(Some((MediaType::Movie, 0))),
        (Op::RequestSeason, Some(season)) if (1..=i32::MAX as i64).contains(&season) => {
            Ok(Some((MediaType::Tv, season)))
        }
        (Op::RequestApprove | Op::RequestDecline, None) => Ok(None),
        _ => Err("invalid Seerr operation"),
    }
}

fn decision(op: Op) -> Result<&'static str> {
    match op {
        Op::RequestApprove => Ok("approve"),
        Op::RequestDecline => Ok("decline"),
        _ => Err("invalid Seerr decision"),
    }
}

async fn get(provider: &Provider, actor: i64, path: &str) -> Result<Value> {
    match provider.seerr(actor, Method::GET, path, None).await? {
        (200, value) if value.is_object() => Ok(value),
        _ => Err("Seerr evidence unavailable"),
    }
}

fn validate_actor(value: &Value, actor: i64, media: Option<MediaType>) -> Result<i64> {
    if number(&value["id"], 1)? != actor {
        return Err("Seerr actor mismatch");
    }
    let permissions = number(&value["permissions"], 0)?;
    if permissions & !KNOWN_PERMISSIONS != 0 {
        return Err("unknown Seerr permissions");
    }
    if let Some(media) = media {
        let media_permission = match media {
            MediaType::Movie => REQUEST_MOVIE,
            MediaType::Tv => REQUEST_TV,
        };
        if actor <= MANAGER
            || permissions & !CREATOR_PERMISSIONS != 0
            || permissions & (REQUEST | media_permission) == 0
        {
            return Err("Seerr requester is not restricted");
        }
    } else if actor != MANAGER || permissions & (ADMIN | MANAGE_REQUESTS) == 0 {
        return Err("Seerr management actor is not authorized");
    }
    Ok(permissions)
}

async fn actor_permissions(
    provider: &Provider,
    actor: i64,
    media: Option<MediaType>,
) -> Result<i64> {
    let identity = get(provider, actor, &format!("{API}/auth/me")).await?;
    validate_actor(&identity, actor, media)
}

fn quota(value: &Value, media: MediaType) -> Result<Value> {
    let quota = &value[media.as_str()];
    let limit = number(&quota["limit"], 0)?;
    let used = number(&quota["used"], 0)?;
    if quota["restricted"].as_bool() != Some(false) {
        return Err("Seerr request quota unavailable or exhausted");
    }
    if limit == 0 {
        if used != 0 || !quota["remaining"].is_null() {
            return Err("inconsistent Seerr request quota");
        }
    } else if number(&quota["remaining"], 1)? != limit - used {
        return Err("inconsistent Seerr request quota");
    }
    Ok(json!([limit, used]))
}

fn season_list(value: &Value, media: MediaType, pending_only: bool) -> Result<Vec<i64>> {
    // POST creation serializes a newly constructed movie entity, where the
    // seasons field is undefined. GET returns the eager relation as [].
    if value.is_null() && media == MediaType::Movie {
        return Ok(Vec::new());
    }
    let rows = array(value)?;
    if rows.len() > MAX_REQUEST_SEASONS || (media == MediaType::Movie) != rows.is_empty() {
        return Err("unsupported Seerr request season scope");
    }
    let mut seasons = Vec::with_capacity(rows.len());
    for season in rows {
        if pending_only && season["status"].as_i64() != Some(PENDING) {
            return Err("Seerr season is no longer pending");
        }
        seasons.push(number(&season["seasonNumber"], 0)?);
    }
    seasons.sort_unstable();
    if seasons.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err("duplicate Seerr request seasons");
    }
    Ok(seasons)
}

fn request_scope(value: &Value, pending_only: bool) -> Result<Vec<i64>> {
    let media = MediaType::from_response(&value["type"])?;
    if MediaType::from_response(&value["media"]["mediaType"])? != media {
        return Err("Seerr request media identity mismatch");
    }
    let quality = value["is4k"].as_bool().ok_or("unknown Seerr quality")?;
    let mut scope = vec![
        number(&value["media"]["id"], 1)?,
        number(&value["media"]["tmdbId"], 1)?,
        media.code(),
        i64::from(quality),
    ];
    scope.extend(season_list(&value["seasons"], media, pending_only)?);
    Ok(scope)
}

fn decision_scope(value: &Value, target: i64, pending_only: bool) -> Result<Vec<i64>> {
    let requester = number(&value["requestedBy"]["id"], 1)?;
    let mut digest = Sha256::new();
    digest.update(b"seerr-requester");
    digest.update(target.to_be_bytes());
    digest.update(requester.to_be_bytes());
    let bytes = digest.finalize();
    let mut identity = [0; 8];
    identity.copy_from_slice(&bytes[..8]);
    let mut scope = vec![i64::from_be_bytes(identity) & i64::MAX];
    scope.extend(request_scope(value, pending_only)?);
    Ok(scope)
}

fn has_covered_request(info: &Value, media: MediaType, season: i64) -> Result<bool> {
    for existing in array(&info["requests"])? {
        let quality = existing["is4k"]
            .as_bool()
            .ok_or("unknown Seerr request quality")?;
        let status = number(&existing["status"], 1)?;
        if status > COMPLETED {
            return Err("unknown Seerr request status");
        }
        if quality || matches!(status, DECLINED | COMPLETED) {
            continue;
        }
        if media == MediaType::Movie
            || season_list(&existing["seasons"], media, false)?.contains(&season)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn requestable_status(value: &Value) -> Result<i64> {
    match number(value, 1)? {
        status @ (1 | 7) => Ok(status), // Unknown or deleted.
        2..=6 => Err("Seerr media already covered or blocked"),
        _ => Err("unknown Seerr media status"),
    }
}

fn catalog(value: &Value, tmdb: i64, media: MediaType, season: i64) -> Result<Value> {
    if number(&value["id"], 1)? != tmdb {
        return Err("Seerr catalog identity mismatch");
    }
    let mut catalog_season_id = 0;
    if media == MediaType::Tv {
        for entry in array(&value["seasons"])? {
            if number(&entry["seasonNumber"], 0)? != season {
                continue;
            }
            if catalog_season_id != 0 || number(&entry["episodeCount"], 1).is_err() {
                return Err("invalid Seerr catalog season");
            }
            catalog_season_id = number(&entry["id"], 1)?;
        }
        if catalog_season_id == 0 {
            return Err("Seerr catalog season unavailable");
        }
    }

    let info = &value["mediaInfo"];
    if info.is_null() {
        return Ok(json!([catalog_season_id]));
    }
    if number(&info["tmdbId"], 1)? != tmdb || MediaType::from_response(&info["mediaType"])? != media
    {
        return Err("Seerr library identity mismatch");
    }
    let media_id = number(&info["id"], 1)?;
    let parent_status = number(&info["status"], 1)?;
    if parent_status >= 6 || media == MediaType::Movie {
        requestable_status(&info["status"])?;
    }
    if has_covered_request(info, media, season)? {
        return Err("Seerr request already exists");
    }

    let mut season_status = 0;
    if media == MediaType::Tv {
        for entry in array(&info["seasons"])? {
            if number(&entry["seasonNumber"], 0)? == season {
                if season_status != 0 {
                    return Err("duplicate Seerr library seasons");
                }
                season_status = requestable_status(&entry["status"])?;
            }
        }
        if season_status == 0 && parent_status == 5 {
            return Err("Seerr season availability is unclear");
        }
    }
    Ok(json!([
        catalog_season_id,
        media_id,
        parent_status,
        season_status
    ]))
}

fn supported_decision(value: &Value) -> Result<()> {
    // Seerr can route advanced requests to alternate services, profiles and
    // roots. These effects have no supported preview in this adapter.
    if [
        "serverId",
        "profileId",
        "rootFolder",
        "languageProfileId",
        "tags",
    ]
    .iter()
    .any(|field| !value[*field].is_null())
        || value["ignoreQuota"].as_bool() != Some(false)
        || value["isAutoRequest"].as_bool() != Some(false)
    {
        return Err("unsupported Seerr request overrides");
    }
    Ok(())
}

pub(super) async fn prepare(spec: Spec, engine: &Engine) -> Result<Prepared> {
    let provider = engine.provider("seerr")?;
    if let Some((media, season)) = created_media(spec)? {
        let actor = provider.requester()?;
        let permissions = actor_permissions(provider, actor, Some(media)).await?;
        let limits = get(provider, actor, &format!("{API}/user/{actor}/quota")).await?;
        let quota = quota(&limits, media)?;
        let item = get(
            provider,
            actor,
            &format!("{API}/{}/{}", media.as_str(), spec.target),
        )
        .await?;
        let catalog = catalog(&item, spec.target, media, season)?;
        return Ok(Prepared {
            scope: vec![spec.target, season],
            evidence: json!({"actor":actor,"permissions":permissions,"quota":quota,"catalog":catalog}),
        });
    }

    let permissions = actor_permissions(provider, MANAGER, None).await?;
    let item = get(provider, MANAGER, &format!("{API}/request/{}", spec.target)).await?;
    if number(&item["id"], 1)? != spec.target || item["status"].as_i64() != Some(PENDING) {
        return Err("Seerr request is no longer pending");
    }
    supported_decision(&item)?;
    let scope = decision_scope(&item, spec.target, true)?;
    let updated =
        crate::safe::utc_date(&item["updatedAt"]).ok_or("unknown Seerr request revision")?;
    Ok(Prepared {
        scope,
        evidence: json!({"permissions":permissions,"updated":updated}),
    })
}

fn check_creation(
    item: &Value,
    target: i64,
    media: MediaType,
    season: i64,
    actor: i64,
) -> Result<i64> {
    let scope = request_scope(item, true)?;
    let expected_seasons: &[i64] = if media == MediaType::Tv {
        std::slice::from_ref(&season)
    } else {
        &[]
    };
    if scope[1..4] != [target, media.code(), 0]
        || scope[4..] != *expected_seasons
        || item["status"].as_i64() != Some(PENDING)
        || number(&item["requestedBy"]["id"], 1)? != actor
        || item["ignoreQuota"].as_bool() != Some(false)
        || item["isAutoRequest"].as_bool() != Some(false)
    {
        return Err("Seerr creation acknowledgement did not match");
    }
    number(&item["id"], 1)
}

fn check_decision(item: &Value, spec: Spec, scope: &[i64]) -> Result<i64> {
    supported_decision(item)?;
    let status = number(&item["status"], 1)?;
    if number(&item["id"], 1)? != spec.target
        || number(&item["modifiedBy"]["id"], 1)? != MANAGER
        || decision_scope(item, spec.target, false)? != scope
        || !matches!(
            (spec.op, status),
            (Op::RequestApprove, APPROVED | COMPLETED | HANDOFF_FAILED)
                | (Op::RequestDecline, DECLINED)
        )
    {
        return Err("Seerr decision acknowledgement did not match");
    }
    Ok(status)
}

fn outcome(state: State, job: i64, note: &'static str) -> Outcome {
    Outcome {
        delivery: None,
        state,
        job: Some(job),
        job_started_at: None,
        note,
    }
}

pub(super) async fn dispatch(spec: Spec, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
    let provider = engine.provider("seerr")?;
    let id = if let Some((media, season)) = created_media(spec)? {
        let actor = provider.requester()?;
        if number(&fresh.evidence["actor"], 1)? != actor || fresh.scope != [spec.target, season] {
            return Err("Seerr requester approval changed");
        }
        let mut payload = json!({"mediaType":media.as_str(),"mediaId":spec.target});
        if media == MediaType::Tv {
            payload["seasons"] = json!([season]);
        }
        let (status, item) = provider
            .seerr(
                actor,
                Method::POST,
                &format!("{API}/request"),
                Some(&payload),
            )
            .await?;
        match status {
            201 => check_creation(&item, spec.target, media, season, actor)?,
            202 => return Ok(Outcome::new(State::Failed, "seerr_no_available_season")),
            403 | 409 => return Ok(Outcome::new(State::Failed, "seerr_creation_rejected")),
            _ => return Err("Seerr creation unconfirmed"),
        }
    } else {
        let transition = decision(spec.op)?;
        let path = format!("{API}/request/{}/{transition}", spec.target);
        let (status, item) = provider.seerr(MANAGER, Method::POST, &path, None).await?;
        match status {
            200 => match check_decision(&item, spec, &fresh.scope)? {
                HANDOFF_FAILED => {
                    return Ok(outcome(State::Failed, spec.target, "seerr_handoff_failed"));
                }
                COMPLETED => {
                    return Ok(outcome(
                        State::Accepted,
                        spec.target,
                        "seerr_completion_acknowledged",
                    ));
                }
                _ => spec.target,
            },
            403 | 409 => return Ok(Outcome::new(State::Failed, "seerr_decision_rejected")),
            _ => return Err("Seerr decision unconfirmed"),
        }
    };
    Ok(outcome(State::Accepted, id, "seerr_request_acknowledged"))
}

pub(super) async fn verify(spec: Spec, engine: &Engine, record: &Record) -> Result<Outcome> {
    let Some(job) = record.job else {
        return Ok(Outcome::new(State::Unknown, "seerr_request_unconfirmed"));
    };
    let provider = engine.provider("seerr")?;
    let creation = created_media(spec)?;
    let actor = if creation.is_some() {
        provider.requester()?
    } else {
        MANAGER
    };
    let Ok(item) = get(provider, actor, &format!("{API}/request/{job}")).await else {
        return Ok(outcome(record.state, job, "seerr_request_unconfirmed"));
    };
    let confirmed = if let Some((media, season)) = creation {
        (record.scope == [spec.target, season]
            && check_creation(&item, spec.target, media, season, actor).ok() == Some(job))
        .then_some(PENDING)
    } else if job == spec.target {
        check_decision(&item, spec, &record.scope).ok()
    } else {
        None
    };
    Ok(match confirmed {
        Some(HANDOFF_FAILED) => outcome(State::Failed, job, "seerr_handoff_failed"),
        Some(COMPLETED) => outcome(State::Verified, job, "seerr_request_completed"),
        Some(_) => outcome(State::Verified, job, "seerr_request_observed"),
        None => outcome(State::Unknown, job, "seerr_request_unconfirmed"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending_tv() -> Value {
        json!({
            "id":31,"type":"tv","status":1,"is4k":false,
            "media":{"id":12,"tmdbId":34,"mediaType":"tv"},
            "requestedBy":{"id":2},"ignoreQuota":false,"isAutoRequest":false,
            "seasons":[{"seasonNumber":2,"status":1}]
        })
    }

    #[test]
    fn requester_must_be_distinct_and_have_only_normal_request_bits() {
        for mask in [REQUEST, REQUEST_MOVIE, REQUEST | REQUEST_TV] {
            assert_eq!(
                validate_actor(
                    &json!({"id":2,"permissions":mask}),
                    2,
                    Some(MediaType::Movie)
                ),
                Ok(mask)
            );
        }
        for mask in [
            0,
            REQUEST_TV,
            REQUEST | 1,
            REQUEST | ADMIN,
            REQUEST | 4,
            REQUEST | 8,
            REQUEST | MANAGE_REQUESTS,
            REQUEST | 128,
            REQUEST | 8192,
            REQUEST | 8_388_608,
            REQUEST | (1 << 29),
            -1,
        ] {
            assert!(
                validate_actor(
                    &json!({"id":2,"permissions":mask}),
                    2,
                    Some(MediaType::Movie)
                )
                .is_err()
            );
        }
        assert!(
            validate_actor(
                &json!({"id":1,"permissions":REQUEST}),
                1,
                Some(MediaType::Movie)
            )
            .is_err()
        );
        assert!(
            validate_actor(
                &json!({"id":1,"permissions":ADMIN}),
                2,
                Some(MediaType::Movie)
            )
            .is_err()
        );
        assert!(validate_actor(&json!({"id":1,"permissions":"2"}), 1, None).is_err());
        assert_eq!(
            validate_actor(&json!({"id":1,"permissions":ADMIN}), 1, None),
            Ok(ADMIN)
        );
        assert!(validate_actor(&json!({"id":1,"permissions":REQUEST}), 1, None).is_err());
    }

    #[test]
    fn requires_authoritative_and_internally_consistent_quota() {
        assert_eq!(
            quota(
                &json!({"tv":{"limit":5,"used":4,"remaining":1,"restricted":false}}),
                MediaType::Tv
            ),
            Ok(json!([5, 4]))
        );
        assert_eq!(
            quota(
                &json!({"tv":{"limit":0,"used":0,"restricted":false}}),
                MediaType::Tv
            ),
            Ok(json!([0, 0]))
        );
        for invalid in [
            json!({"limit":5,"used":5,"remaining":0,"restricted":true}),
            json!({"limit":5,"used":4,"remaining":2,"restricted":false}),
            json!({"limit":5,"used":4,"remaining":1}),
            json!({"limit":0,"used":1,"restricted":false}),
        ] {
            assert!(quota(&json!({"tv":invalid}), MediaType::Tv).is_err());
        }
    }

    #[test]
    fn catalog_requires_exact_nonempty_season_and_rejects_covered_media() {
        let mut item = json!({"id":34,"seasons":[{"id":456,"seasonNumber":2,"episodeCount":8}]});
        assert_eq!(catalog(&item, 34, MediaType::Tv, 2), Ok(json!([456])));
        assert!(catalog(&item, 34, MediaType::Tv, 1).is_err());
        assert!(catalog(&item, 35, MediaType::Tv, 2).is_err());
        item["mediaInfo"] = json!({"id":12,"tmdbId":34,"mediaType":"tv","status":4,"seasons":[{"seasonNumber":2,"status":1}],"requests":[]});
        assert_eq!(
            catalog(&item, 34, MediaType::Tv, 2),
            Ok(json!([456, 12, 4, 1]))
        );
        item["mediaInfo"]["requests"] = json!([pending_tv()]);
        assert!(catalog(&item, 34, MediaType::Tv, 2).is_err());
        item["mediaInfo"]["requests"] = json!([]);
        item["mediaInfo"]["seasons"][0]["status"] = json!(5);
        assert!(catalog(&item, 34, MediaType::Tv, 2).is_err());
        item["seasons"][0]["episodeCount"] = json!(0);
        assert!(catalog(&item, 34, MediaType::Tv, 2).is_err());
    }

    #[test]
    fn creation_acknowledgement_is_pending_for_exact_actor_media_and_season() {
        let item = pending_tv();
        assert_eq!(check_creation(&item, 34, MediaType::Tv, 2, 2), Ok(31));
        assert!(check_creation(&item, 34, MediaType::Tv, 3, 2).is_err());
        assert!(check_creation(&item, 34, MediaType::Tv, 2, 3).is_err());
        assert!(check_creation(&item, 12, MediaType::Tv, 2, 2).is_err());
        for (field, invalid) in [
            ("status", json!(2)),
            ("is4k", json!(true)),
            ("ignoreQuota", json!(true)),
            ("isAutoRequest", json!(true)),
            (
                "seasons",
                json!([{"seasonNumber":2,"status":1},{"seasonNumber":3,"status":1}]),
            ),
        ] {
            let mut item = pending_tv();
            item[field] = invalid;
            assert!(check_creation(&item, 34, MediaType::Tv, 2, 2).is_err());
        }
        let movie = json!({"id":31,"type":"movie","status":1,"is4k":false,
            "media":{"id":12,"tmdbId":34,"mediaType":"movie"},"requestedBy":{"id":2},
            "ignoreQuota":false,"isAutoRequest":false});
        assert_eq!(check_creation(&movie, 34, MediaType::Movie, 0, 2), Ok(31));
    }

    #[test]
    fn decisions_bind_whole_scope_and_reject_routing_and_actor_changes() {
        let mut item = pending_tv();
        item["seasons"] = json!([{"seasonNumber":3,"status":1},{"seasonNumber":0,"status":1},{"seasonNumber":2,"status":1}]);
        let scope = decision_scope(&item, 31, true).unwrap();
        assert_eq!(scope[1..], [12, 34, 2, 0, 0, 2, 3]);
        assert_ne!(scope[0], 2);
        let approve = Spec {
            op: Op::RequestApprove,
            target: 31,
            param: None,
        };
        let decline = Spec {
            op: Op::RequestDecline,
            ..approve
        };
        item["modifiedBy"] = json!({"id":MANAGER});
        for status in [APPROVED, HANDOFF_FAILED, COMPLETED] {
            item["status"] = json!(status);
            assert_eq!(check_decision(&item, approve, &scope), Ok(status));
            assert!(check_decision(&item, decline, &scope).is_err());
        }
        item["status"] = json!(DECLINED);
        assert!(check_decision(&item, approve, &scope).is_err());
        assert_eq!(check_decision(&item, decline, &scope), Ok(DECLINED));
        item["status"] = json!(APPROVED);
        let approved = item;
        for (field, invalid) in [
            ("modifiedBy", json!({"id":3})),
            ("requestedBy", json!({"id":3})),
            ("is4k", json!(true)),
            ("serverId", json!(0)),
            ("profileId", json!(1)),
            ("rootFolder", json!("/a/folder")),
            ("languageProfileId", json!(1)),
            ("tags", json!([])),
            ("seasons", json!([{"seasonNumber":2,"status":1}])),
        ] {
            let mut changed = approved.clone();
            changed[field] = invalid;
            assert!(check_decision(&changed, approve, &scope).is_err());
        }
    }
}
