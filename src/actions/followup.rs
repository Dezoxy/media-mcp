//! Construct read-only checklists from the trusted plan. No provider or dispatch access.
use super::{
    Op, Result,
    journal::{Record, State},
};
use serde_json::{Value, json};

fn step(record: &Record) -> &'static str {
    match record.state {
        State::Pending | State::Approved if record.legacy_recovery() => "reassess",
        State::Pending => "local_review",
        State::Approved => "await_dispatch",
        State::Dispatching => "wait_for_status",
        State::Accepted | State::Running
            if matches!(
                record.spec.op,
                Op::PlexRefresh | Op::PlexStop | Op::PlexMatch | Op::PlexScan | Op::Warm
            ) =>
        {
            "reconcile"
        }
        State::Accepted | State::Running => "verify_once",
        State::Unknown => "reconcile",
        State::Failed => "inspect_failure",
        State::Stale | State::Expired => "reassess",
        State::Verified => "collect_diagnostics",
        State::Resolved => "manually_closed",
    }
}

fn check(tool: &'static str, arguments: Value) -> Value {
    json!({"tool":tool,"arguments":arguments})
}

fn page(tool: &'static str) -> Value {
    check(tool, json!({"page":1}))
}

fn movie(tmdb: i64) -> Value {
    check("media_trace_movie", json!({"tmdb_id":tmdb}))
}

fn checks(record: &Record) -> Result<Vec<Value>> {
    use Op::*;
    let target = record.spec.target;
    let scope = record.scope.as_slice();
    let mut list = Vec::new();
    match (record.spec.op, scope) {
        (MovieSearch | MovieRefresh | MovieMonitor, [tmdb, ..]) => list.push(movie(*tmdb)),
        (MovieAdd, _) => list.push(movie(target)),
        (EpisodeSearch, [_, tvdb, season, episode, _]) => {
            if u16::try_from(*season).is_ok() && (1..=i64::from(u16::MAX)).contains(episode) {
                list.push(check(
                    "media_trace_episode",
                    json!({
                        "tvdb_id":tvdb,"season":season,"episode":episode
                    }),
                ));
            }
            list.push(page("sonarr_queue"));
            list.push(page("sonarr_history"));
        }
        (EpisodeMonitor | SeriesMonitor | SeriesRefresh | SeriesAdd | SeasonSearch, _) => {
            list.push(page("sonarr_queue"));
            list.push(page("sonarr_history"));
            list.push(page("sonarr_missing"));
        }
        (RequestMovie, _) => {
            list.push(page("seerr_requests"));
            list.push(movie(target));
        }
        (RequestSeason, _) => {
            // A TV TMDb identifier is never a TVDB series identifier.
            list.push(page("seerr_requests"));
            list.push(page("sonarr_queue"));
        }
        (RequestApprove | RequestDecline, [_, _, tmdb, kind, _, ..]) => {
            list.push(page("seerr_requests"));
            if record.spec.op == RequestApprove {
                if *kind == 1 {
                    list.push(movie(*tmdb));
                } else {
                    list.push(page("sonarr_queue"));
                }
            }
        }
        (SubtitleMovie, _) => list.push(check("bazarr_movie", json!({"radarr_id":target}))),
        (SubtitleEpisode, _) => {
            list.push(check("bazarr_episode", json!({"sonarr_episode_id":target})))
        }
        (CancelTranslation, _) => list.push(page("lingarr_queue")),
        (ProbeMovie | ScrapeMovie, [tmdb, ..]) => {
            list.push(movie(*tmdb));
            list.push(check("flodni_torrent_health", json!({})));
        }
        (ProbeEpisode | ScrapeEpisode, _) => {
            list.push(page("sonarr_history"));
            list.push(check("flodni_torrent_health", json!({})));
            list.push(check("flodni_sessions", json!({})));
        }
        (Download, _) => {
            let episode = record.spec.param.is_some_and(|p| p % 2 != 0);
            list.push(if episode {
                check("bazarr_episode", json!({"sonarr_episode_id":target}))
            } else {
                check("bazarr_movie", json!({"radarr_id":target}))
            });
        }
        (WizCreate | WizRevoke, _) => list.push(check("wizarr_status", json!({}))),
        (Delete | Replace, _) => list.push(check("flodni_library_audit", json!({}))),
        (PlexStop, _) => list.push(check("plex_sessions", json!({}))),
        (Warm | Evict | Repair, _) => list.push(check("flodni_library_audit", json!({}))),
        (Translate | Retry, _) => list.push(if record.spec.param == Some(2) {
            check("bazarr_episode", json!({"sonarr_episode_id":target}))
        } else {
            check("bazarr_movie", json!({"radarr_id":target}))
        }),
        (PlexRefresh | PlexScan | PlexMatch, _) => {
            list.push(check("plex_item", json!({"rating_key":target})));
            list.push(check("plex_sessions", json!({})));
        }
        _ => return Err("invalid follow-up scope"),
    }
    Ok(list)
}

fn limits(op: Op) -> &'static str {
    use Op::*;
    match op {
        EpisodeMonitor | SeriesMonitor | MovieMonitor => {
            "A monitoring flag cannot confirm acquisition or file availability."
        }
        SeriesRefresh | MovieRefresh => {
            "Refresh completion cannot confirm import, file integrity or playback."
        }
        MovieSearch | SeasonSearch | EpisodeSearch => {
            "A completed search may grab nothing. Check queue, import and playback independently."
        }
        MovieAdd | SeriesAdd => {
            "A catalogue entry can exist without any files. Check matching identifiers and import evidence."
        }
        RequestMovie | RequestSeason | RequestApprove | RequestDecline => {
            "Request state alone cannot establish the acquisition, import or playback result."
        }
        SubtitleMovie | SubtitleEpisode => {
            "A provider search installs no subtitle. Check the exact track separately."
        }
        CancelTranslation => {
            "Check provider output and billing. Cancellation can race with completion."
        }
        ProbeMovie | ProbeEpisode => {
            "A sampled range cannot establish full playback or justify replacing a file."
        }
        ScrapeMovie | ScrapeEpisode => {
            "Tracker data cannot establish readability. A missing health entry can reflect sampling."
        }
        WizCreate | WizRevoke => {
            "Aggregate status cannot verify one native invitation. Check actual Plex access independently. Never recreate a lost link."
        }
        Download => "Inspect the new subtitle track independently.",
        Delete | Replace => {
            "Inspect the quarantined link, saved metadata and retained Arr record before further changes. Restoring the link depends on torrent availability."
        }
        PlexStop | PlexMatch | PlexScan => {
            "Provider acceptance cannot establish completion. Inspect the item or session independently."
        }
        Warm | Evict | Repair => "An acknowledged cache change or probe cannot guarantee playback.",
        Translate | Retry => {
            "Check Bazarr before resubmitting. A newly indexed Hungarian subtitle cannot identify the original job."
        }
        PlexRefresh => {
            "Inspect the exact item in Plex. A timestamp change cannot attribute completion to this request."
        }
    }
}

pub(super) fn describe(record: &Record) -> Result<Value> {
    let scope = record.spec.summary(&record.scope)?;
    let inspect = matches!(
        record.state,
        State::Verified | State::Failed | State::Unknown | State::Resolved
    ) || (record.state == State::Accepted
        && matches!(
            record.spec.op,
            Op::PlexRefresh | Op::PlexStop | Op::PlexMatch | Op::PlexScan | Op::Warm
        ));
    let diagnostics = if inspect { checks(record)? } else { Vec::new() };
    let evidence_limit = if record.legacy_recovery() {
        "Check the historical library entry, saved artifacts and Arr record independently."
    } else if super::restricted::is_automatic(record.spec) {
        "Check the library path, saved original link text and metadata, and the retained Arr record. Restoring the link depends on torrent availability."
    } else {
        limits(record.spec.op)
    };
    Ok(json!({
        "operation":record.spec.op.name(),"state":record.state,"target_id":record.spec.target,
        "scope":scope,"owner_step":step(record),
        "diagnostic_checks":diagnostics,"evidence_limit":evidence_limit,
        "executable":false,"repair_confirmed":false,"source":"journal_only",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::Spec;

    fn sample(op: Op, scope: &[i64]) -> Record {
        Record {
            id: "private-plan".into(),
            spec: Spec {
                op,
                target: 12,
                param: None,
            },
            binding: "private-binding".into(),
            scope: scope.to_vec(),
            created: 100,
            expires: 400,
            updated: 120,
            state: State::Verified,
            job: None,
            job_started_at: None,
            note: "private-note".into(),
        }
    }

    #[test]
    fn use_only_known_external_ids_for_traces() {
        let mut season = sample(Op::RequestSeason, &[12, 3]);
        season.spec.param = Some(3);
        let tv = describe(&season).unwrap();
        assert_eq!(
            tv["diagnostic_checks"],
            json!([page("seerr_requests"), page("sonarr_queue")])
        );
        let approved = sample(Op::RequestApprove, &[5555, 3, 33, 1, 0]);
        let report = describe(&approved).unwrap();
        assert_eq!(
            report["diagnostic_checks"],
            json!([page("seerr_requests"), movie(33)])
        );
        assert!(!report.to_string().contains("5555"));
        assert!(!report.to_string().contains("private-"));
        assert_eq!(
            describe(&sample(Op::RequestDecline, &approved.scope)).unwrap()["diagnostic_checks"],
            json!([page("seerr_requests")])
        );
        let unsupported = sample(Op::EpisodeSearch, &[4, 9, 1, 65536, 3]);
        assert_eq!(
            describe(&unsupported).unwrap()["diagnostic_checks"],
            json!([page("sonarr_queue"), page("sonarr_history")])
        );
    }

    #[test]
    fn unresolved_and_manually_closed_actions_cannot_prove_repair() {
        let mut plex = sample(Op::PlexRefresh, &[1, 2]);
        for (state, expected) in [
            (State::Dispatching, "wait_for_status"),
            (State::Accepted, "reconcile"),
            (State::Unknown, "reconcile"),
            (State::Failed, "inspect_failure"),
            (State::Resolved, "manually_closed"),
            (State::Expired, "reassess"),
        ] {
            plex.state = state;
            let response = describe(&plex).unwrap();
            assert_eq!(response["owner_step"], expected);
            assert_eq!(response["executable"], false);
            assert_eq!(response["repair_confirmed"], false);
            if state == State::Accepted {
                assert_eq!(
                    response["diagnostic_checks"][0],
                    check("plex_item", json!({"rating_key":12}))
                );
            }
        }
    }

    #[test]
    fn subtitle_and_flodni_checks_preserve_provider_namespaces() {
        for (op, scope, first) in [
            (
                Op::SubtitleEpisode,
                vec![4, 1, 2, 7],
                check("bazarr_episode", json!({"sonarr_episode_id":12})),
            ),
            (
                Op::SubtitleMovie,
                vec![7],
                check("bazarr_movie", json!({"radarr_id":12})),
            ),
            (Op::ProbeMovie, vec![95, 3, 7], movie(95)),
            (
                Op::ScrapeEpisode,
                vec![4, 2, 1, 45, 2],
                page("sonarr_history"),
            ),
            (
                Op::CancelTranslation,
                vec![4, 1, 0, 0, 1, 1],
                page("lingarr_queue"),
            ),
        ] {
            let response = describe(&sample(op, &scope)).unwrap();
            assert_eq!(response["diagnostic_checks"][0], first);
            assert!(response.get("plan_id").is_none());
        }
    }
}
