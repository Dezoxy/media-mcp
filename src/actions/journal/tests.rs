use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::Command;
use std::sync::{Arc, Barrier};
use std::thread;

use tempfile::TempDir;

use super::*;

const NOW: i64 = 1_900_000_000;
const BINDING: &str = "000000000000000000000000000000000000000000000000000000000000beef";

fn fixture() -> (TempDir, PathBuf, Journal, Journal) {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("journal");
    let server = Journal::open(&dir, true).unwrap();
    let owner = Journal::open(&dir, false).unwrap();
    (tmp, dir, server, owner)
}

fn spec(target: i64) -> Spec {
    Spec {
        op: Op::EpisodeMonitor,
        target,
        param: Some(0),
    }
}

#[test]
fn exact_plan_requires_local_approval_and_single_claim() {
    let (_tmp, _dir, server, owner) = fixture();
    let plan = server
        .propose(spec(8), BINDING, &[0, 5, i64::MAX], NOW)
        .unwrap();
    assert!(is_lower_hex(&plan.id, 32));
    assert_eq!(plan.spec, spec(8));
    assert_eq!(plan.binding, BINDING);
    assert_eq!(plan.scope, [0, 5, i64::MAX]);
    assert_eq!(plan.created, NOW);
    assert_eq!(plan.expires, NOW + PLAN_TTL);
    assert_eq!(plan.state, State::Pending);
    assert_eq!(plan.note, "proposed");
    assert_eq!(plan.job, None);
    assert!(owner.propose(spec(9), BINDING, &[], NOW).is_err());
    assert!(server.approve(&plan.id, NOW).is_err());
    assert!(server.claim(&plan.id, NOW).is_err());
    assert!(owner.approve("not an action plan ID", NOW).is_err());
    assert_eq!(owner.get(&plan.id, NOW).unwrap().scope, plan.scope);
    let approved = owner.approve(&plan.id, NOW + 1).unwrap();
    assert_eq!(approved.state, State::Approved);
    assert_eq!(approved.updated, NOW + 1);
    assert!(owner.approve(&plan.id, NOW + 1).is_err());
    assert!(owner.claim(&plan.id, NOW + 1).is_err());
    assert_eq!(
        server.claim(&plan.id, NOW + 2).unwrap().state,
        State::Dispatching
    );
    assert!(server.claim(&plan.id, NOW + 2).is_err());
    assert!(owner.resolve(&plan.id, NOW + 2).is_err());
}

#[test]
fn legacy_recovery_plans_cannot_be_approved_or_claimed() {
    let (_tmp, _dir, server, owner) = fixture();
    for (op, param) in [(Op::Delete, Some(1)), (Op::Replace, Some(8))] {
        let plan = server
            .propose(
                Spec {
                    op,
                    target: 42,
                    param,
                },
                BINDING,
                &[1, 41, 43, 1024],
                NOW,
            )
            .unwrap();
        assert!(plan.review().is_err());
        assert!(owner.approve(&plan.id, NOW + 1).is_err());
        assert!(server.claim(&plan.id, NOW + 1).is_err());
        let current = owner.get(&plan.id, NOW + 1).unwrap();
        assert_eq!(current.state, State::Pending);
        assert_eq!(
            current.describe().unwrap()["scope"]["legacy_protocol"],
            true
        );
    }
}

#[test]
fn accepted_running_and_unknown_have_distinct_audit_events() {
    let (_tmp, _dir, server, owner) = fixture();
    let plan = server.propose(spec(8), BINDING, &[], NOW).unwrap();
    let id = &plan.id;
    owner.approve(id, NOW + 1).unwrap();
    server.claim(id, NOW + 2).unwrap();
    assert!(
        server
            .finish(id, State::Dispatching, State::Pending, None, "no", NOW + 3)
            .is_err()
    );
    assert!(
        server
            .finish(
                id,
                State::Dispatching,
                State::Accepted,
                Some((0, None)),
                "no",
                NOW + 3
            )
            .is_err()
    );
    assert!(
        server
            .finish(
                id,
                State::Dispatching,
                State::Failed,
                None,
                "URL /secret",
                NOW + 3
            )
            .is_err()
    );
    assert!(
        owner
            .finish(
                id,
                State::Dispatching,
                State::Accepted,
                Some((10, None)),
                "accepted",
                NOW + 3
            )
            .is_err()
    );
    let accepted = server
        .finish(
            id,
            State::Dispatching,
            State::Accepted,
            Some((10, None)),
            "accepted",
            NOW + 3,
        )
        .unwrap();
    assert_eq!(accepted.state, State::Accepted);
    assert_eq!(accepted.job, Some(10));
    assert!(
        server
            .finish(
                id,
                State::Dispatching,
                State::Unknown,
                None,
                "late",
                NOW + 4
            )
            .is_err()
    );
    assert!(
        server
            .finish(
                id,
                State::Accepted,
                State::Running,
                Some((11, None)),
                "running",
                NOW + 4
            )
            .is_err()
    );
    let running = server
        .finish(
            id,
            State::Accepted,
            State::Running,
            None,
            "running",
            NOW + 4,
        )
        .unwrap();
    assert_eq!(running.job, Some(10));
    let unknown = server
        .finish(
            id,
            State::Running,
            State::Unknown,
            None,
            "poll_timeout",
            NOW + 5,
        )
        .unwrap();
    assert_eq!(unknown.state, State::Unknown);
    assert!(server.propose(spec(8), BINDING, &[], NOW + 5).is_err());
    assert!(server.resolve(id, NOW + 5).is_err());
    let resolved = owner.resolve(id, NOW + 6).unwrap();
    assert_eq!(resolved.state, State::Resolved);
    assert_eq!(resolved.job, Some(10));
    assert!(server.claim(id, NOW + 6).is_err());
    assert_ne!(
        server.propose(spec(8), BINDING, &[], NOW + 6).unwrap().id,
        *id
    );

    let events = server
        .transaction(|tx| {
            let mut stmt = db(
                tx.prepare("SELECT state, at FROM events WHERE plan_id = ?1 ORDER BY sequence")
            )?;
            let events =
                db(stmt.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))))?;
            db(events.collect::<rusqlite::Result<Vec<_>>>())
        })
        .unwrap();
    let states = [
        "pending",
        "approved",
        "dispatching",
        "accepted",
        "running",
        "unknown",
        "resolved",
    ];
    for (index, ((state, at), expected)) in events.iter().zip(states).enumerate() {
        assert_eq!(state, expected);
        assert_eq!(*at, NOW + i64::try_from(index).unwrap());
    }
    assert_eq!(events.len(), states.len());
}

#[test]
fn approval_and_claim_expire_at_exact_deadline() {
    let (_tmp, _dir, server, owner) = fixture();
    let pending = server.propose(spec(1), BINDING, &[], NOW).unwrap();
    let approved = server.propose(spec(2), BINDING, &[], NOW).unwrap();
    owner.approve(&approved.id, NOW + PLAN_TTL - 1).unwrap();
    assert_eq!(
        owner.approve(&pending.id, NOW + PLAN_TTL).unwrap_err(),
        "action plan has expired"
    );
    assert_eq!(
        server.claim(&approved.id, NOW + PLAN_TTL).unwrap_err(),
        "action plan has expired"
    );
    for id in [&pending.id, &approved.id] {
        let expired = server.get(id, NOW).unwrap();
        assert_eq!(expired.state, State::Expired);
        assert_eq!(expired.updated, NOW + PLAN_TTL);
        assert!(owner.approve(id, NOW + 1).is_err());
    }
    assert!(
        server
            .propose(spec(1), BINDING, &[], NOW + PLAN_TTL)
            .is_ok()
    );
}

#[test]
fn concurrent_proposals_and_claims_have_one_winner() {
    let (_tmp, _dir, server, owner) = fixture();
    let server = Arc::new(server);
    let racers = || Arc::new(Barrier::new(8));
    let barrier = racers();
    let proposals: Vec<_> = (0..8)
        .map(|_| {
            let (server, barrier) = (server.clone(), barrier.clone());
            thread::spawn(move || {
                barrier.wait();
                server.propose(spec(1), BINDING, &[], NOW)
            })
        })
        .collect();
    let mut plans: Vec<_> = proposals
        .into_iter()
        .filter_map(|t| t.join().unwrap().ok())
        .collect();
    assert_eq!(plans.len(), 1);
    let first = &plans.pop().unwrap().id;
    let second = server.propose(spec(2), BINDING, &[], NOW).unwrap().id;
    owner.approve(first, NOW + 1).unwrap();
    owner.approve(&second, NOW + 1).unwrap();
    let barrier = racers();
    let claims: Vec<_> = (0..8)
        .map(|idx| {
            let (server, barrier) = (server.clone(), barrier.clone());
            let id = if idx % 2 == 0 {
                first.clone()
            } else {
                second.clone()
            };
            thread::spawn(move || {
                barrier.wait();
                server.claim(&id, NOW + 2)
            })
        })
        .collect();
    assert_eq!(
        claims
            .into_iter()
            .filter_map(|t| t.join().unwrap().ok())
            .count(),
        1
    );
}

#[test]
fn interrupted_server_helper() {
    let Some(dir) = std::env::var_os("MEDIA_MCP_TEST_INTERRUPTED_JOURNAL") else {
        return;
    };
    let id = std::env::var("MEDIA_MCP_TEST_INTERRUPTED_PLAN").unwrap();
    let server = Journal::open(Path::new(&dir), true).unwrap();
    server.claim(&id, NOW + 1).unwrap();
    std::process::exit(0);
}

#[test]
fn restart_recovers_abandoned_dispatch_without_replay() {
    let (_tmp, dir, server, owner) = fixture();
    assert!(Journal::open(&dir, true).is_err());
    let plan = server.propose(spec(3), BINDING, &[], NOW).unwrap();
    owner.approve(&plan.id, NOW).unwrap();
    drop(server);
    let module = module_path!().split_once("::").unwrap().1;
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("{module}::interrupted_server_helper")])
        .env("MEDIA_MCP_TEST_INTERRUPTED_JOURNAL", &dir)
        .env("MEDIA_MCP_TEST_INTERRUPTED_PLAN", &plan.id)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        owner.get(&plan.id, NOW + 2).unwrap().state,
        State::Dispatching
    );
    let restarted = Journal::open(&dir, true).unwrap();
    let recovered = restarted.get(&plan.id, NOW + 2).unwrap();
    assert_eq!(recovered.state, State::Unknown);
    assert_eq!(recovered.note, "interrupted_dispatch");
    assert!(restarted.claim(&plan.id, NOW + 2).is_err());
    assert!(restarted.propose(spec(3), BINDING, &[], NOW + 2).is_err());
    assert_eq!(
        owner.resolve(&plan.id, NOW + 2).unwrap().state,
        State::Resolved
    );
}

#[test]
fn rolling_quotas_survive_restart_and_include_consumed_claims() {
    let (_tmp, dir, server, owner) = fixture();
    let plans: Vec<_> = (1..=PROPOSALS_PER_HOUR)
        .map(|target| server.propose(spec(target), BINDING, &[], NOW).unwrap())
        .collect();
    assert_eq!(
        server
            .propose(spec(100), BINDING, &[], NOW + 3599)
            .unwrap_err(),
        "action proposal quota reached"
    );
    for (index, plan) in plans.iter().take(4).enumerate() {
        owner.approve(&plan.id, NOW).unwrap();
        if index < usize::try_from(DISPATCHES_PER_MINUTE).unwrap() {
            server.claim(&plan.id, NOW).unwrap();
            server
                .finish(
                    &plan.id,
                    State::Dispatching,
                    State::Failed,
                    None,
                    "failed",
                    NOW,
                )
                .unwrap();
        }
    }
    drop(server);
    let server = Journal::open(&dir, true).unwrap();
    assert_eq!(
        server.claim(&plans[3].id, NOW + 59).unwrap_err(),
        "action dispatch quota reached"
    );
    assert_eq!(
        server.claim(&plans[3].id, NOW + 60).unwrap().state,
        State::Dispatching
    );
    assert!(server.propose(spec(100), BINDING, &[], NOW + 3600).is_ok());
}

#[test]
fn maintains_expiry_and_purges_plan_events_after_retention_period() {
    let (_tmp, _dir, server, owner) = fixture();
    let recent = server.propose(spec(1), BINDING, &[], NOW).unwrap();
    let old = server
        .propose(spec(2), BINDING, &[], NOW - RETENTION - 1)
        .unwrap();
    owner.approve(&old.id, old.created).unwrap();
    server.claim(&old.id, old.created).unwrap();
    server
        .finish(
            &old.id,
            State::Dispatching,
            State::Verified,
            None,
            "verified",
            NOW - 1,
        )
        .unwrap();
    server.maintain(NOW + PLAN_TTL).unwrap();
    assert_eq!(
        server.get(&recent.id, NOW + PLAN_TTL).unwrap().state,
        State::Expired
    );
    assert_eq!(
        server.get(&old.id, NOW).unwrap_err(),
        "action plan not found"
    );
    let count: i64 = server
        .transaction(|tx| {
            db(tx.query_row(
                "SELECT count(*) FROM events WHERE plan_id = ?1",
                [&old.id],
                |r| r.get(0),
            ))
        })
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn validates_scope_format_and_numeric_bounds() {
    let (_tmp, _dir, server, _owner) = fixture();
    assert!(server.propose(spec(0), BINDING, &[], NOW).is_err());
    assert!(server.propose(spec(1), "not a digest", &[], NOW).is_err());
    assert!(server.propose(spec(1), BINDING, &[-1], NOW).is_err());
    assert!(
        server
            .propose(spec(1), BINDING, &[0; MAX_SCOPE + 1], NOW)
            .is_err()
    );
    let plan = server
        .propose(spec(1), BINDING, &[i64::MAX; MAX_SCOPE], NOW)
        .unwrap();
    assert_eq!(plan.scope.len(), MAX_SCOPE);
    server
        .transaction(|tx| {
            db(tx.execute(
                "UPDATE plans SET scope = '[1, 2]' WHERE id = ?1",
                [&plan.id],
            ))?;
            Ok(())
        })
        .unwrap();
    assert!(server.get(&plan.id, NOW).is_err());
}

#[test]
fn rejects_unsafe_directory_links_and_ancestors() {
    let (_tmp, dir, server, _owner) = fixture();
    let parent = dir.parent().unwrap();
    let link = parent.join("link");
    symlink(&dir, &link).unwrap();
    assert!(Journal::open(&link, true).is_err());
    assert!(Journal::open(&link, false).is_err());
    assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o7777, 0o700);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Journal::open(&dir, false).is_err());
    assert!(server.propose(spec(1), BINDING, &[], NOW).is_err());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let untrusted = parent.join("group_writable");
    fs::create_dir(&untrusted).unwrap();
    fs::set_permissions(&untrusted, fs::Permissions::from_mode(0o775)).unwrap();
    assert!(Journal::open(&untrusted.join("journal"), true).is_err());
}

#[test]
fn rejects_unsafe_database_and_sidecars() {
    let (_tmp, dir, server, owner) = fixture();
    let database = dir.join(DB_NAME);
    assert_eq!(fs::metadata(&database).unwrap().mode() & 0o7777, 0o600);
    fs::set_permissions(&database, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(Journal::open(&dir, false).is_err());
    fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
    let copy = dir.join("hardlink");
    fs::hard_link(&database, &copy).unwrap();
    assert!(Journal::open(&dir, false).is_err());
    assert!(server.maintain(NOW).is_err());
    fs::remove_file(&copy).unwrap();
    let rollback = dir.join("actions.sqlite3-journal");
    symlink(&database, &rollback).unwrap();
    assert!(owner.maintain(NOW).is_err());
    fs::remove_file(&rollback).unwrap();
    drop(owner);
    drop(server);
    let elsewhere = dir.join("original");
    fs::rename(&database, &elsewhere).unwrap();
    symlink(&elsewhere, &database).unwrap();
    assert!(Journal::open(&dir, true).is_err());
}

#[test]
fn rollback_sidecar_inherits_database_permissions() {
    let (_tmp, dir, server, _owner) = fixture();
    let rollback = dir.join("actions.sqlite3-journal");
    server.transaction(|tx| {
        db(tx.execute("INSERT INTO plans VALUES (
            lower(hex(randomblob(16))), 'monitor', 1, NULL, ?1, '[]', 0, 300, 0, 'pending', NULL, 'test', NULL)", [BINDING]))?;
        let meta = fs::symlink_metadata(&rollback).unwrap();
        assert!(validate_file(&meta).is_ok());
        Ok(())
    }).unwrap();
    assert!(!rollback.exists());
}

#[test]
fn server_migrates_v1_without_losing_approval_or_rewriting_existing_jobs() {
    let (_tmp, dir, server, owner) = fixture();
    let plan = server.propose(spec(8), BINDING, &[], NOW).unwrap();
    owner.approve(&plan.id, NOW + 1).unwrap();
    let pending = server.propose(spec(9), BINDING, &[], NOW).unwrap();
    owner.approve(&pending.id, NOW + 1).unwrap();
    server.claim(&pending.id, NOW + 2).unwrap();
    server
        .finish(
            &pending.id,
            State::Dispatching,
            State::Accepted,
            Some((4, None)),
            "accepted",
            NOW + 3,
        )
        .unwrap();
    drop(owner);
    server
        .transaction(|tx| {
            db(tx.execute_batch(
                "ALTER TABLE plans DROP COLUMN job_started_at; PRAGMA user_version=1;",
            ))
        })
        .unwrap();
    drop(server);
    assert!(Journal::open(&dir, false).is_err());
    let migrated = Journal::open(&dir, true).unwrap();
    assert_eq!(
        migrated.get(&plan.id, NOW + 4).unwrap().state,
        State::Approved
    );
    let receipt = migrated.get(&pending.id, NOW + 4).unwrap();
    assert_eq!((receipt.job, receipt.job_started_at), (Some(4), None));
    assert!(Journal::open(&dir, false).is_ok());
}

#[test]
fn scrape_start_time_is_immutable_across_restart_and_polling() {
    let (_tmp, dir, server, owner) = fixture();
    let plan = server
        .propose(
            Spec {
                op: Op::ScrapeMovie,
                target: 8,
                param: None,
            },
            BINDING,
            &[3, 4, 5],
            NOW,
        )
        .unwrap();
    let id = &plan.id;
    owner.approve(id, NOW + 1).unwrap();
    server.claim(id, NOW + 2).unwrap();
    server
        .finish(
            id,
            State::Dispatching,
            State::Accepted,
            Some((7, Some(NOW))),
            "accepted",
            NOW + 3,
        )
        .unwrap();
    drop(server);
    let reopened = Journal::open(&dir, true).unwrap();
    for start in [None, Some(0), Some(NOW + 1)] {
        assert!(
            reopened
                .finish(
                    id,
                    State::Accepted,
                    State::Verified,
                    Some((7, start)),
                    "completed",
                    NOW + 4
                )
                .is_err()
        );
    }
    let final_record = reopened
        .finish(
            id,
            State::Accepted,
            State::Verified,
            Some((7, Some(NOW))),
            "completed",
            NOW + 4,
        )
        .unwrap();
    assert_eq!(final_record.job_started_at, Some(NOW));
}

#[test]
fn chat_confirmation_rolls_back_when_busy_and_expires_without_a_grant() {
    let (_tmp, _dir, server, _) = fixture();
    let first = server
        .propose(spec(1), BINDING, &[8, 1, 3, 1], NOW)
        .unwrap();
    let second = server
        .propose(spec(2), BINDING, &[8, 1, 4, 1], NOW)
        .unwrap();
    server
        .claim_reviewed(&first.id, NOW, Some(&first.review().unwrap()))
        .unwrap();
    let review = second.review().unwrap();
    assert_eq!(
        server
            .claim_reviewed(&second.id, NOW, Some(&review))
            .unwrap_err(),
        "action dispatch is at capacity"
    );
    assert_eq!(server.get(&second.id, NOW).unwrap().state, State::Pending);
    assert!(
        server
            .claim_reviewed(&second.id, NOW + PLAN_TTL, Some(&review))
            .is_err()
    );
    assert_eq!(
        server.get(&second.id, NOW + PLAN_TTL).unwrap().state,
        State::Expired
    );
}
