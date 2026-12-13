//! An operator-controlled local health sample. MCP callers cannot attest health.
use super::Result;
use rustix::{
    fs::{Mode, OFlags},
    process::geteuid,
};
use serde::Deserialize;
use std::{fs::File, io::Read, os::unix::fs::MetadataExt, path::Path};

const DENIED: &str = "require fresh idle playback, healthy storage and clear maintenance";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    observed_at: i64,
    playback_idle: bool,
    storage_healthy: bool,
    maintenance_clear: bool,
}

pub(super) fn check(path: Option<&Path>, now: i64, op: super::Op) -> Result<()> {
    let path = path.ok_or(DENIED)?;
    // Refuse unsafe ancestors, links, FIFOs and non-private snapshots.
    let trusted = super::journal::trusted_path(path)?;
    let file = File::from(
        rustix::fs::open(
            trusted,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| DENIED)?,
    );
    let meta = file.metadata().map_err(|_| DENIED)?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.len() > 1024
        || ![0, geteuid().as_raw()].contains(&meta.uid())
        || !matches!(meta.mode() & 0o7777, 0o400 | 0o600)
    {
        return Err(DENIED);
    }
    let mut bytes = Vec::new();
    file.take(1025)
        .read_to_end(&mut bytes)
        .map_err(|_| DENIED)?;
    if bytes.len() > 1024 {
        return Err(DENIED);
    }
    let sample: Evidence = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
    if !(now.saturating_sub(30)..=now).contains(&sample.observed_at)
        || (!sample.playback_idle && op != super::Op::PlexStop)
        || !sample.storage_healthy
        || !sample.maintenance_clear
    {
        return Err(DENIED);
    }
    Ok(())
}
