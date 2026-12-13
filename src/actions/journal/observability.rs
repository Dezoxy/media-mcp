use std::collections::BTreeMap;

use rusqlite::{Params, Transaction};
use serde_json::{Value, json};

use super::{
    DB_ERROR, DISPATCHES_PER_MINUTE, Journal, PROPOSALS_PER_HOUR, RETENTION, Result, State, db,
};

const DAY: i64 = 24 * 60 * 60;
const STATES: [State; 11] = [
    State::Pending,
    State::Approved,
    State::Dispatching,
    State::Accepted,
    State::Running,
    State::Verified,
    State::Failed,
    State::Unknown,
    State::Expired,
    State::Stale,
    State::Resolved,
];

fn by_state(
    tx: &Transaction<'_>,
    sql: &str,
    params: impl Params,
) -> Result<BTreeMap<&'static str, i64>> {
    let mut counts: BTreeMap<_, _> = STATES.iter().map(|state| (state.name(), 0)).collect();
    let mut statement = db(tx.prepare(sql))?;
    let mut rows = db(statement.query(params))?;
    while let Some(row) = db(rows.next())? {
        let name: String = db(row.get(0))?;
        let state = State::parse(&name).ok_or(DB_ERROR)?;
        counts.insert(state.name(), db(row.get(1))?);
    }
    Ok(counts)
}

fn count(tx: &Transaction<'_>, sql: &str, params: impl Params) -> Result<i64> {
    db(tx.query_row(sql, params, |row| row.get(0)))
}

impl Journal {
    pub(in crate::actions) fn summary(&self, now: i64) -> Result<Value> {
        self.require_role(true)?;
        if now < 0 {
            return Err("invalid action journal time");
        }
        let lookback = now.saturating_sub(DAY);
        let retained_since = now.saturating_sub(RETENTION);
        self.transaction(|tx| {
            // Project expiration and retention boundaries without updating the
            // journal. Recent event counts reflect only recorded transitions.
            let plans = by_state(
                tx,
                "SELECT CASE WHEN state IN ('pending', 'approved') AND expires <= ?1
                             THEN 'expired' ELSE state END AS current_state, count(*)
                   FROM plans WHERE created > ?2 GROUP BY current_state",
                [now, retained_since],
            )?;
            let events = by_state(
                tx,
                "SELECT events.state, count(*) FROM events JOIN plans ON plans.id = events.plan_id
                   WHERE plans.created > ?1 AND events.at > ?2 AND events.at <= ?3
                   GROUP BY events.state",
                [retained_since, lookback, now],
            )?;
            let interrupted = count(
                tx,
                "SELECT count(*) FROM events JOIN plans ON plans.id = events.plan_id
                   WHERE plans.created > ?1 AND events.at > ?2 AND events.at <= ?3
                     AND events.state = 'unknown' AND events.note = 'interrupted_dispatch'",
                [retained_since, lookback, now],
            )?;
            let old_unknown = count(
                tx,
                "SELECT count(*) FROM plans
                   WHERE created > ?1 AND state = 'unknown' AND updated < ?2",
                [retained_since, lookback],
            )?;
            // Use the same admission predicates as propose and claim. A
            // future-dated row still consumes a quota after a clock rollback.
            let proposals = count(
                tx,
                "SELECT count(*) FROM plans WHERE created > ?1",
                [now.saturating_sub(60 * 60)],
            )?;
            let claims = count(
                tx,
                "SELECT count(*) FROM events WHERE state = 'dispatching' AND at > ?1",
                [now.saturating_sub(60)],
            )?;
            let active = count(tx, "SELECT count(*) FROM plans WHERE state = 'dispatching'", [])?;
            let accepted = plans[State::Accepted.name()];
            let running = plans[State::Running.name()];
            let unknown = plans[State::Unknown.name()];
            Ok(json!({
                "observed_at": now,
                "events_24h": {
                    "window_seconds": DAY, "by_state": events, "interrupted_dispatches": interrupted,
                },
                "retained_plans": { "total": plans.values().sum::<i64>(), "by_state": plans },
                "unresolved": {
                    "total": accepted + running + unknown,
                    "accepted": accepted, "running": running, "unknown": unknown,
                    "unknown_older_than_24h": old_unknown,
                },
                "capacity": { "active_dispatches": active, "dispatch_limit": 1 },
                "quotas": {
                    "proposals": { "used": proposals, "limit": PROPOSALS_PER_HOUR, "window_seconds": 3600 },
                    "dispatch_claims": { "used": claims, "limit": DISPATCHES_PER_MINUTE, "window_seconds": 60 },
                },
            }))
        })
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::actions::journal::PLAN_TTL;
    use crate::actions::{Op, Spec};

    const NOW: i64 = 1_900_000_000;
    const BINDING: &str = "000000000000000000000000000000000000000000000000000000000000beef";

    fn fixture() -> (TempDir, Journal, Journal) {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("journal");
        let server = Journal::open(&dir, true).unwrap();
        let owner = Journal::open(&dir, false).unwrap();
        (tmp, server, owner)
    }

    fn propose(server: &Journal, target: i64, at: i64) -> String {
        let spec = Spec {
            op: Op::EpisodeMonitor,
            target,
            param: Some(0),
        };
        server.propose(spec, BINDING, &[], at).unwrap().id
    }

    fn claim(server: &Journal, owner: &Journal, target: i64, at: i64) -> String {
        let id = propose(server, target, at);
        owner.approve(&id, at).unwrap();
        server.claim(&id, at).unwrap();
        id
    }

    #[test]
    fn empty_summary_has_fixed_zero_counts_and_requires_the_server() {
        let (_tmp, server, owner) = fixture();
        let summary = server.summary(NOW).unwrap();
        assert_eq!(summary["observed_at"], NOW);
        for section in ["events_24h", "retained_plans"] {
            let counts = summary[section]["by_state"].as_object().unwrap();
            assert_eq!(counts.len(), STATES.len());
            for state in STATES {
                assert_eq!(counts[state.name()], 0);
            }
        }
        assert_eq!(
            summary["capacity"],
            json!({"active_dispatches":0,"dispatch_limit":1})
        );
        assert_eq!(summary["unresolved"]["total"], 0);
        assert!(owner.summary(NOW).is_err());
        assert!(server.summary(-1).is_err());
    }

    #[test]
    fn recent_events_and_retained_unresolved_plans_have_distinct_counts() {
        let (_tmp, server, owner) = fixture();
        let old = NOW - 2 * DAY;
        let id = claim(&server, &owner, 987654321, old);
        server
            .finish(
                &id,
                State::Dispatching,
                State::Unknown,
                None,
                "private_test_note",
                old,
            )
            .unwrap();

        let id = claim(&server, &owner, 2, NOW - DAY);
        server
            .finish(
                &id,
                State::Dispatching,
                State::Accepted,
                None,
                "accepted",
                NOW - DAY,
            )
            .unwrap();

        let recent = NOW - 1000;
        let resolved = claim(&server, &owner, 3, recent);
        server
            .finish(
                &resolved,
                State::Dispatching,
                State::Unknown,
                None,
                "interrupted_dispatch",
                recent,
            )
            .unwrap();
        owner.resolve(&resolved, recent + 1).unwrap();

        let completed = claim(&server, &owner, 4, recent + 2);
        server
            .finish(
                &completed,
                State::Dispatching,
                State::Running,
                None,
                "running",
                recent + 2,
            )
            .unwrap();
        server
            .finish(
                &completed,
                State::Running,
                State::Verified,
                None,
                "verified",
                recent + 3,
            )
            .unwrap();

        let summary = server.summary(NOW).unwrap();
        assert_eq!(summary["retained_plans"]["total"], 4);
        assert_eq!(summary["retained_plans"]["by_state"]["running"], 0);
        assert_eq!(summary["events_24h"]["by_state"]["pending"], 2);
        assert_eq!(summary["events_24h"]["by_state"]["accepted"], 0);
        assert_eq!(summary["events_24h"]["by_state"]["running"], 1);
        assert_eq!(summary["events_24h"]["by_state"]["verified"], 1);
        assert_eq!(summary["events_24h"]["by_state"]["unknown"], 1);
        assert_eq!(summary["events_24h"]["by_state"]["resolved"], 1);
        assert_eq!(summary["events_24h"]["interrupted_dispatches"], 1);
        assert_eq!(
            summary["unresolved"],
            json!({
                "total":2, "accepted":1, "running":0, "unknown":1, "unknown_older_than_24h":1,
            })
        );
        let encoded = summary.to_string();
        for private in [
            id.as_str(),
            resolved.as_str(),
            BINDING,
            "987654321",
            "private_test_note",
            "episode_monitor",
        ] {
            assert!(!encoded.contains(private));
        }
    }

    #[test]
    fn summary_projects_expiry_and_retention_without_recording_transitions() {
        let (_tmp, server, owner) = fixture();
        let old = NOW - RETENTION;
        let id = claim(&server, &owner, 1, old);
        server
            .finish(
                &id,
                State::Dispatching,
                State::Unknown,
                None,
                "uncertain",
                old,
            )
            .unwrap();
        let pending = propose(&server, 2, NOW - PLAN_TTL);
        let approved = propose(&server, 3, NOW - PLAN_TTL);
        owner.approve(&approved, NOW - PLAN_TTL).unwrap();

        let summary = server.summary(NOW).unwrap();
        assert_eq!(summary["retained_plans"]["total"], 2);
        assert_eq!(summary["retained_plans"]["by_state"]["expired"], 2);
        assert_eq!(summary["events_24h"]["by_state"]["expired"], 0);
        assert_eq!(summary["unresolved"]["unknown"], 0);
        server
            .transaction(|tx| {
                assert_eq!(
                    super::super::get_record(tx, &pending)?.state,
                    State::Pending
                );
                assert_eq!(
                    super::super::get_record(tx, &approved)?.state,
                    State::Approved
                );
                assert_eq!(super::super::get_record(tx, &id)?.state, State::Unknown);
                Ok(())
            })
            .unwrap();
        server.maintain(NOW).unwrap();
        assert_eq!(
            server.summary(NOW).unwrap()["events_24h"]["by_state"]["expired"],
            2
        );
    }

    #[test]
    fn capacity_and_durable_quota_use_admission_boundaries() {
        let (_tmp, server, owner) = fixture();
        propose(&server, 1, NOW - 3600);
        propose(&server, 2, NOW - 3599);
        for (target, at) in [(3, NOW - 60), (4, NOW - 59), (5, NOW - 30)] {
            let id = claim(&server, &owner, target, at);
            server
                .finish(
                    &id,
                    State::Dispatching,
                    State::Failed,
                    None,
                    "provider_failure",
                    at,
                )
                .unwrap();
        }
        let id = claim(&server, &owner, 6, NOW);
        let summary = server.summary(NOW).unwrap();
        assert_eq!(summary["capacity"]["active_dispatches"], 1);
        assert_eq!(
            summary["quotas"]["proposals"],
            json!({"used":5,"limit":20,"window_seconds":3600})
        );
        assert_eq!(
            summary["quotas"]["dispatch_claims"],
            json!({"used":3,"limit":3,"window_seconds":60})
        );
        assert_eq!(summary["events_24h"]["by_state"]["dispatching"], 4);
        assert_eq!(summary["events_24h"]["by_state"]["failed"], 3);
        server
            .finish(
                &id,
                State::Dispatching,
                State::Stale,
                None,
                "revalidation_failed",
                NOW,
            )
            .unwrap();
        let later = server.summary(NOW + 1).unwrap();
        assert_eq!(later["capacity"]["active_dispatches"], 0);
        assert_eq!(later["quotas"]["dispatch_claims"]["used"], 2);
        assert_eq!(later["events_24h"]["by_state"]["stale"], 1);
    }
}
