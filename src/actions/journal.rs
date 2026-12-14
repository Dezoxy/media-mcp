mod observability;

use std::fs::{self, DirBuilder, File, Metadata, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Row, Transaction, TransactionBehavior, params,
};
use rustix::fs::{Mode, OFlags};
use rustix::process::geteuid;
use serde::Serialize;

use super::{Op, Result, Spec};

const DB_NAME: &str = "actions.sqlite3";
const PLAN_TTL: i64 = 5 * 60;
const RETENTION: i64 = 30 * 24 * 60 * 60;
const PROPOSALS_PER_HOUR: i64 = 20;
const DISPATCHES_PER_MINUTE: i64 = 3;
const MAX_SCOPE: usize = 128;
const MAX_SCOPE_BYTES: usize = 2 + MAX_SCOPE * 19 + MAX_SCOPE - 1;
const DB_ERROR: &str = "action journal unavailable";
const UNSAFE_DIR: &str = "action journal directory or parent is unsafe";
const UNSAFE_FILE: &str = "action journal file is unsafe";
const SCHEMA: &str = "
    CREATE TABLE plans (
        id TEXT PRIMARY KEY NOT NULL CHECK(length(id) = 32 AND id NOT GLOB '*[^0-9a-f]*'),
        op TEXT NOT NULL,
        target INTEGER NOT NULL CHECK(target > 0),
        param INTEGER CHECK(param >= 0),
        binding TEXT NOT NULL CHECK(length(binding) = 64 AND binding NOT GLOB '*[^0-9a-f]*'),
        scope TEXT NOT NULL CHECK(length(scope) <= 2561),
        created INTEGER NOT NULL CHECK(created >= 0),
        expires INTEGER NOT NULL CHECK(expires = created + 300),
        updated INTEGER NOT NULL CHECK(updated >= created),
        state TEXT NOT NULL CHECK(state IN ('pending', 'approved', 'dispatching', 'accepted',
            'running', 'verified', 'failed', 'unknown', 'expired', 'stale', 'resolved')),
        job INTEGER CHECK(job > 0),
        note TEXT NOT NULL CHECK(length(note) BETWEEN 1 AND 48 AND note NOT GLOB '*[^a-z0-9_]*'),
        job_started_at INTEGER CHECK(job_started_at IS NULL OR (job_started_at > 0 AND job IS NOT NULL))
    ) STRICT;
    CREATE INDEX plans_created ON plans(created);
    CREATE UNIQUE INDEX plans_open_target ON plans(op, target)
        WHERE state IN ('pending', 'approved', 'dispatching', 'accepted', 'running', 'unknown');
    CREATE UNIQUE INDEX plans_single_dispatch ON plans(state) WHERE state = 'dispatching';
    CREATE TABLE events (
        sequence INTEGER PRIMARY KEY,
        plan_id TEXT NOT NULL REFERENCES plans(id) ON DELETE CASCADE,
        state TEXT NOT NULL,
        at INTEGER NOT NULL,
        note TEXT NOT NULL
    ) STRICT;
    CREATE INDEX events_plan ON events(plan_id);
    CREATE INDEX events_quota ON events(state, at);
    CREATE TRIGGER record_proposal AFTER INSERT ON plans BEGIN
        INSERT INTO events(plan_id, state, at, note) VALUES (NEW.id, NEW.state, NEW.updated, NEW.note);
    END;
    CREATE TRIGGER record_transition AFTER UPDATE OF state ON plans WHEN OLD.state <> NEW.state BEGIN
        INSERT INTO events(plan_id, state, at, note) VALUES (NEW.id, NEW.state, NEW.updated, NEW.note);
    END;
    PRAGMA user_version = 2;
";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum State {
    Pending,
    Approved,
    Dispatching,
    Accepted,
    Running,
    Verified,
    Failed,
    Unknown,
    Expired,
    Stale,
    Resolved,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Dispatching => "dispatching",
            Self::Accepted => "accepted",
            Self::Running => "running",
            Self::Verified => "verified",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
            Self::Expired => "expired",
            Self::Stale => "stale",
            Self::Resolved => "resolved",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        match name {
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            "dispatching" => Some(Self::Dispatching),
            "accepted" => Some(Self::Accepted),
            "running" => Some(Self::Running),
            "verified" => Some(Self::Verified),
            "failed" => Some(Self::Failed),
            "unknown" => Some(Self::Unknown),
            "expired" => Some(Self::Expired),
            "stale" => Some(Self::Stale),
            "resolved" => Some(Self::Resolved),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(super) struct Record {
    pub id: String,
    pub spec: Spec,
    pub binding: String,
    pub scope: Vec<i64>,
    pub created: i64,
    pub expires: i64,
    pub updated: i64,
    pub state: State,
    pub job: Option<i64>,
    pub job_started_at: Option<i64>,
    pub note: String,
}

pub(super) struct Journal {
    connection: Mutex<Connection>,
    dir: PathBuf,
    // The server holds an exclusive flock on the directory for its lifetime.
    directory: File,
    database: Metadata,
    server: bool,
}

impl Journal {
    pub(super) fn open(dir: &Path, server: bool) -> Result<Self> {
        let dir = private_directory(dir, server)?;
        let directory = File::from(
            rustix::fs::open(
                &dir,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| UNSAFE_DIR)?,
        );
        if server {
            directory
                .try_lock()
                .map_err(|_| "action journal already has a server or cannot be locked")?;
        }
        validate_directory(&directory, &dir)?;

        let path = dir.join(DB_NAME);
        if server && metadata(&path)?.is_none() {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|_| DB_ERROR)?;
        }
        let database = metadata(&path)?.ok_or("action journal has not been initialized")?;
        validate_file(&database)?;
        validate_sidecars(&dir)?;
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let connection = db(Connection::open_with_flags(&path, flags))?;
        db(connection.busy_timeout(Duration::from_secs(2)))?;
        let mode: String =
            db(connection.pragma_query_value(None, "journal_mode", |row| row.get(0)))?;
        if mode != "delete" {
            return Err("action journal must use rollback mode");
        }
        db(connection.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;
            PRAGMA synchronous=EXTRA; PRAGMA fullfsync=ON; PRAGMA temp_store=MEMORY;
            PRAGMA secure_delete=ON;",
        ))?;

        let journal = Self {
            connection: Mutex::new(connection),
            dir,
            directory,
            database,
            server,
        };
        journal.transaction(|tx| {
            let version: i64 = db(tx.pragma_query_value(None, "user_version", |row| row.get(0)))?;
            match version {
                0 if server => {
                    let empty: bool = db(tx.query_row(
                        "SELECT count(*) = 0 FROM sqlite_schema",
                        [],
                        |row| row.get(0),
                    ))?;
                    if !empty {
                        return Err("action journal schema is unsupported");
                    }
                    db(tx.execute_batch(SCHEMA))?;
                }
                1 if server => db(tx.execute_batch(
                    "ALTER TABLE plans ADD COLUMN job_started_at INTEGER
                        CHECK(job_started_at IS NULL OR (job_started_at > 0 AND job IS NOT NULL));
                     PRAGMA user_version = 2;",
                ))?,
                2 => {}
                _ => return Err("action journal schema is unsupported"),
            }
            if server {
                // The lifetime lock proves no previous server can still be dispatching.
                db(tx.execute(
                    "UPDATE plans SET state = 'unknown', updated = max(updated, ?1),
                    note = 'interrupted_dispatch' WHERE state = 'dispatching'",
                    [unix_time()?],
                ))?;
            }
            Ok(())
        })?;
        Ok(journal)
    }

    pub(super) fn propose(
        &self,
        spec: Spec,
        binding: &str,
        scope: &[i64],
        now: i64,
    ) -> Result<Record> {
        self.require_role(true)?;
        let expires = now
            .checked_add(PLAN_TTL)
            .filter(|_| now >= 0)
            .ok_or("invalid action journal time")?;
        if spec.target <= 0
            || spec.param.is_some_and(|param| param < 0)
            || !is_lower_hex(binding, 64)
            || !valid_scope(scope)
        {
            return Err("invalid action plan fields");
        }
        let scope = serde_json::to_string(scope).map_err(|_| "invalid action plan fields")?;
        self.transaction(|tx| {
            expire(tx, None, now)?;
            let recent: i64 = db(tx.query_row("SELECT count(*) FROM plans WHERE created > ?1",
                [now.saturating_sub(3600)], |row| row.get(0)))?;
            if recent >= PROPOSALS_PER_HOUR {
                return Err("action proposal quota reached");
            }
            let duplicate: bool = db(tx.query_row("SELECT EXISTS (SELECT 1 FROM plans
                WHERE op = ?1 AND target = ?2 AND state IN
                ('pending', 'approved', 'dispatching', 'accepted', 'running', 'unknown'))",
                params![spec.op.name(), spec.target], |row| row.get(0)))?;
            if duplicate {
                return Err("an open action plan already exists for this target");
            }
            let id: String = db(tx.query_row("INSERT INTO plans
                (id, op, target, param, binding, scope, created, expires, updated, state, note)
                VALUES(lower(hex(randomblob(16))), ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?6, 'pending', 'proposed')
                RETURNING id", params![spec.op.name(), spec.target, spec.param, binding, scope, now, expires], |row| row.get(0)))?;
            get_record(tx, &id)
        })
    }

    pub(super) fn get(&self, id: &str, now: i64) -> Result<Record> {
        validate_lookup(id, now)?;
        self.transaction(|tx| {
            expire(tx, Some(id), now)?;
            get_record(tx, id)
        })
    }

    pub(super) fn approve(&self, id: &str, now: i64) -> Result<Record> {
        self.require_role(false)?;
        validate_lookup(id, now)?;
        let record = self.transaction(|tx| {
            expire(tx, Some(id), now)?;
            let record = get_record(tx, id)?;
            match record.state {
                State::Pending => {
                    super::restricted::require_current_plan(record.spec, &record.scope)?;
                    transition(tx, record, State::Approved, None, "locally_approved", now)
                }
                State::Expired => Ok(record),
                _ => Err("action plan is not pending"),
            }
        })?;
        reject_expired(record)
    }

    pub(super) fn claim(&self, id: &str, now: i64) -> Result<Record> {
        self.claim_reviewed(id, now, None)
    }

    pub(super) fn claim_reviewed(
        &self,
        id: &str,
        now: i64,
        review: Option<&super::Review>,
    ) -> Result<Record> {
        self.require_role(true)?;
        validate_lookup(id, now)?;
        let record = self.transaction(|tx| {
            expire(tx, Some(id), now)?;
            let record = get_record(tx, id)?;
            super::restricted::require_current_plan(record.spec, &record.scope)?;
            // Compare and consume inside one transaction. A quota failure or
            // concurrent claim must never leave a reusable chat approval.
            let record = match (record.state, review) {
                (State::Approved, None) => record,
                (State::Expired, _) => return Ok(record),
                (State::Pending, Some(expected)) if &record.review()? == expected => {
                    transition(tx, record, State::Approved, None, "chat_confirmed", now)?
                }
                (_, Some(_)) => return Err("review does not match a pending plan"),
                _ => return Err("action plan is not approved"),
            };
            let busy: bool = db(tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM plans WHERE state = 'dispatching')",
                [],
                |row| row.get(0),
            ))?;
            if busy {
                return Err("action dispatch is at capacity");
            }
            let recent: i64 = db(tx.query_row(
                "SELECT count(*) FROM events WHERE state = 'dispatching' AND at > ?1",
                [now.saturating_sub(60)],
                |row| row.get(0),
            ))?;
            if recent >= DISPATCHES_PER_MINUTE {
                return Err("action dispatch quota reached");
            }
            transition(tx, record, State::Dispatching, None, "claimed", now)
        })?;
        reject_expired(record)
    }

    pub(super) fn finish(
        &self,
        id: &str,
        previous: State,
        next: State,
        receipt: Option<(i64, Option<i64>)>,
        note: &'static str,
        now: i64,
    ) -> Result<Record> {
        self.require_role(true)?;
        validate_lookup(id, now)?;
        let (job, started_at) = receipt.map_or((None, None), |(id, start)| (Some(id), start));
        if !matches!(
            (previous, next),
            (
                State::Dispatching,
                State::Accepted
                    | State::Running
                    | State::Verified
                    | State::Failed
                    | State::Unknown
                    | State::Stale
            ) | (
                State::Accepted,
                State::Running | State::Verified | State::Failed | State::Unknown
            ) | (
                State::Running | State::Unknown,
                State::Verified | State::Failed
            ) | (State::Running, State::Unknown)
        ) || job.is_some_and(|job| job <= 0 || next == State::Stale)
            || started_at.is_some_and(|t| t <= 0)
            || !valid_note(note)
        {
            return Err("invalid action journal transition");
        }
        self.transaction(|tx| {
            let mut record = get_record(tx, id)?;
            if record.state != previous {
                return Err("action plan state changed");
            }
            if record.job.is_some()
                && job.is_some()
                && (record.job != job || record.job_started_at != started_at)
            {
                return Err("action job receipt changed");
            }
            record.job_started_at = record.job_started_at.or(started_at);
            let job = job.or(record.job);
            transition(tx, record, next, job, note, now)
        })
    }

    pub(super) fn resolve(&self, id: &str, now: i64) -> Result<Record> {
        self.require_role(false)?;
        validate_lookup(id, now)?;
        self.transaction(|tx| {
            let record = get_record(tx, id)?;
            if !matches!(
                record.state,
                State::Accepted | State::Running | State::Unknown
            ) {
                return Err("action plan cannot be manually resolved");
            }
            let job = record.job;
            transition(tx, record, State::Resolved, job, "manually_resolved", now)
        })
    }

    pub(super) fn maintain(&self, now: i64) -> Result<()> {
        if now < 0 {
            return Err("invalid action journal time");
        }
        self.transaction(|tx| {
            expire(tx, None, now)?;
            db(tx.execute(
                "DELETE FROM plans WHERE created <= ?1",
                [now.saturating_sub(RETENTION)],
            ))?;
            Ok(())
        })
    }

    fn require_role(&self, server: bool) -> Result<()> {
        if self.server == server {
            Ok(())
        } else {
            Err("operation requires the action server or local owner CLI")
        }
    }

    fn transaction<T>(&self, action: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut connection = self.connection.lock().map_err(|_| DB_ERROR)?;
        validate_directory(&self.directory, &self.dir)?;
        let database = metadata(&self.dir.join(DB_NAME))?.ok_or(UNSAFE_FILE)?;
        validate_file(&database)?;
        if !same_inode(&database, &self.database) {
            return Err(UNSAFE_FILE);
        }
        validate_sidecars(&self.dir)?;
        let tx = db(connection.transaction_with_behavior(TransactionBehavior::Immediate))?;
        let value = action(&tx)?;
        db(tx.commit())?;
        Ok(value)
    }
}

fn transition(
    tx: &Transaction<'_>,
    record: Record,
    next: State,
    job: Option<i64>,
    note: &'static str,
    now: i64,
) -> Result<Record> {
    if now < record.updated {
        return Err("action journal time moved backwards");
    }
    let changed = db(tx.execute(
        "UPDATE plans SET state = ?2, job = ?3, note = ?4, updated = ?5, job_started_at = ?7
        WHERE id = ?1 AND state = ?6",
        params![
            record.id,
            next.name(),
            job,
            note,
            now,
            record.state.name(),
            record.job_started_at
        ],
    ))?;
    if changed != 1 {
        return Err("action plan state changed");
    }
    Ok(Record {
        state: next,
        job,
        note: note.to_owned(),
        updated: now,
        ..record
    })
}

fn expire(tx: &Transaction<'_>, id: Option<&str>, now: i64) -> Result<()> {
    db(tx.execute(
        "UPDATE plans SET state = 'expired', updated = expires, note = 'expired'
        WHERE state IN ('pending', 'approved') AND expires <= ?1 AND (?2 IS NULL OR id = ?2)",
        params![now, id],
    ))?;
    Ok(())
}

fn reject_expired(record: Record) -> Result<Record> {
    if record.state == State::Expired {
        Err("action plan has expired")
    } else {
        Ok(record)
    }
}

fn get_record(tx: &Transaction<'_>, id: &str) -> Result<Record> {
    db(tx
        .query_row(
            "SELECT id, op, target, param, binding, scope, created, expires,
        updated, state, job, note, job_started_at FROM plans WHERE id = ?1",
            [id],
            read_record,
        )
        .optional())?
    .ok_or("action plan not found")
}

fn read_record(row: &Row<'_>) -> rusqlite::Result<Record> {
    let state: String = row.get(9)?;
    let op: String = row.get(1)?;
    let raw_scope: String = row.get(5)?;
    let note: String = row.get(11)?;
    if raw_scope.len() > MAX_SCOPE_BYTES || !valid_note(&note) {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let scope: Vec<i64> =
        serde_json::from_str(&raw_scope).map_err(|_| rusqlite::Error::InvalidQuery)?;
    if !valid_scope(&scope) || serde_json::to_string(&scope).as_deref().ok() != Some(&raw_scope) {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(Record {
        id: row.get(0)?,
        spec: Spec {
            op: Op::parse(&op).ok_or(rusqlite::Error::InvalidQuery)?,
            target: row.get(2)?,
            param: row.get(3)?,
        },
        binding: row.get(4)?,
        scope,
        created: row.get(6)?,
        expires: row.get(7)?,
        updated: row.get(8)?,
        state: State::parse(&state).ok_or(rusqlite::Error::InvalidQuery)?,
        job: row.get(10)?,
        job_started_at: row.get(12)?,
        note,
    })
}

fn valid_scope(scope: &[i64]) -> bool {
    scope.len() <= MAX_SCOPE && scope.iter().all(|value| *value >= 0)
}

fn valid_note(note: &str) -> bool {
    (1..=48).contains(&note.len())
        && note
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn validate_lookup(id: &str, now: i64) -> Result<()> {
    if now < 0 {
        return Err("invalid action journal time");
    }
    if !is_lower_hex(id, 32) {
        return Err("invalid action plan ID");
    }
    Ok(())
}

fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn unix_time() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "invalid action journal time")?;
    i64::try_from(elapsed.as_secs()).map_err(|_| "invalid action journal time")
}

fn db<T>(result: rusqlite::Result<T>) -> Result<T> {
    result.map_err(|_| DB_ERROR)
}

fn metadata(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(UNSAFE_FILE),
    }
}

pub(super) fn trusted_path(path: &Path) -> Result<PathBuf> {
    let name = path.file_name().ok_or(UNSAFE_DIR)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = fs::canonicalize(parent).map_err(|_| UNSAFE_DIR)?;
    let owner = geteuid().as_raw();
    // A trusted owner and either restrictive permissions or the sticky bit prevent
    // an unrelated user from moving the journal or replacing one of its ancestors.
    for ancestor in parent.ancestors() {
        let meta = fs::symlink_metadata(ancestor).map_err(|_| UNSAFE_DIR)?;
        if !meta.is_dir()
            || (meta.uid() != 0 && meta.uid() != owner)
            || (meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0)
        {
            return Err(UNSAFE_DIR);
        }
    }
    Ok(parent.join(name))
}

fn private_directory(path: &Path, create: bool) -> Result<PathBuf> {
    let dir = trusted_path(path)?;
    if create {
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return Err(UNSAFE_DIR),
        }
    }
    Ok(dir)
}

fn validate_directory(directory: &File, path: &Path) -> Result<()> {
    let opened = directory.metadata().map_err(|_| UNSAFE_DIR)?;
    let named = fs::symlink_metadata(path).map_err(|_| UNSAFE_DIR)?;
    if !named.is_dir()
        || !same_inode(&opened, &named)
        || named.uid() != geteuid().as_raw()
        || named.mode() & 0o7777 != 0o700
    {
        return Err(UNSAFE_DIR);
    }
    Ok(())
}

fn validate_file(meta: &Metadata) -> Result<()> {
    if !meta.is_file()
        || meta.uid() != geteuid().as_raw()
        || meta.mode() & 0o7777 != 0o600
        || meta.nlink() != 1
    {
        return Err(UNSAFE_FILE);
    }
    Ok(())
}

fn validate_sidecars(dir: &Path) -> Result<()> {
    if let Some(rollback) = metadata(&dir.join("actions.sqlite3-journal"))? {
        validate_file(&rollback)?;
    }
    if metadata(&dir.join("actions.sqlite3-wal"))?.is_some()
        || metadata(&dir.join("actions.sqlite3-shm"))?.is_some()
    {
        return Err("action journal must use rollback mode");
    }
    Ok(())
}

fn same_inode(first: &Metadata, second: &Metadata) -> bool {
    first.dev() == second.dev() && first.ino() == second.ino()
}

#[cfg(test)]
mod tests;
