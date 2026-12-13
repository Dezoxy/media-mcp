use serde_json::{Value, json};

use crate::{
    arr::App,
    probe::Registry,
    safe::{number, utc_date},
};

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_response";
const HISTORY_LIMIT: usize = 10;
const CLOSED_LIMIT: usize = 25;

pub struct Import {
    matched: Match,
    scanned: usize,
    total: u64,
}

enum Match {
    NotInSample,
    Ambiguous,
    Matched {
        date: Option<String>,
        identity: Option<FileIdentity>,
    },
}

struct FileIdentity {
    hash: String,
    basename: String,
}

pub async fn current(registry: &Registry, app: App, local_id: u32, file_id: u32) -> Result<Import> {
    if local_id == 0 || file_id == 0 || local_id > i32::MAX as u32 || file_id > i32::MAX as u32 {
        return Err("invalid_id");
    }
    let (service, parameter) = match app {
        App::Sonarr => ("sonarr", "episodeId"),
        App::Radarr => ("radarr", "movieIds"),
    };
    let response = registry
        .read(
            service,
            "/api/v3/history",
            &[
                ("page", "1"),
                ("pageSize", &HISTORY_LIMIT.to_string()),
                ("sortKey", "date"),
                ("sortDirection", "descending"),
                (parameter, &local_id.to_string()),
                ("eventType", "3"),
            ],
        )
        .await?;
    find_current(&response, app, local_id, file_id)
}

// Only action adapters need the private identity. It never enters an MCP response.
pub(crate) fn action_identity(
    response: &Value,
    app: App,
    local_id: u32,
    file_id: u32,
) -> Result<(String, String)> {
    if response["records"]
        .as_array()
        .is_none_or(|rows| rows.len() > HISTORY_LIMIT)
    {
        return Err(INVALID);
    }
    match find_current(response, app, local_id, file_id)?.matched {
        Match::Matched {
            identity: Some(id), ..
        } => Ok((id.hash, id.basename)),
        _ => Err(INVALID),
    }
}

fn find_current(response: &Value, app: App, local_id: u32, file_id: u32) -> Result<Import> {
    let total = number(&response["totalRecords"]).ok_or(INVALID)?;
    let rows = response["records"].as_array().ok_or(INVALID)?;
    if number(&response["page"]) != Some(1)
        || number(&response["pageSize"]) != Some(HISTORY_LIMIT as u64)
        || total < rows.len() as u64
    {
        return Err(INVALID);
    }
    let rows = &rows[..rows.len().min(HISTORY_LIMIT)];
    if !rows.iter().all(Value::is_object) {
        return Err(INVALID);
    }
    let key = match app {
        App::Sonarr => "episodeId",
        App::Radarr => "movieId",
    };
    let mut matching = rows.iter().filter(|row| {
        row["eventType"] == "downloadFolderImported"
            && number(&row[key]) == Some(local_id.into())
            && number(&row["data"]["fileId"]) == Some(file_id.into())
    });
    let matched = match (matching.next(), matching.next()) {
        (None, _) => Match::NotInSample,
        (Some(_), Some(_)) => Match::Ambiguous,
        (Some(row), None) => Match::Matched {
            date: utc_date(&row["date"]).map(str::to_owned),
            identity: FileIdentity::from_import(row),
        },
    };
    Ok(Import {
        matched,
        scanned: rows.len(),
        total,
    })
}

impl Import {
    pub fn has_identity(&self) -> bool {
        matches!(
            self.matched,
            Match::Matched {
                identity: Some(_),
                ..
            }
        )
    }

    pub fn report(&self) -> Value {
        let (status, date) = match &self.matched {
            Match::NotInSample => ("not_in_sample", None),
            Match::Ambiguous => ("ambiguous", None),
            Match::Matched { date, .. } => ("matched", date.as_deref()),
        };
        json!({
            "status": status, "date": date, "scanned": self.scanned, "total": self.total,
            "truncated": self.total > self.scanned as u64,
        })
    }

    pub fn correlate(&self, sessions: &Value) -> Result<Value> {
        match &self.matched {
            Match::NotInSample => Ok(json!({"status": "import_not_in_sample"})),
            Match::Ambiguous => Ok(json!({"status": "ambiguous"})),
            Match::Matched { identity: None, .. } => {
                Ok(json!({"status": "import_identity_unavailable"}))
            }
            Match::Matched {
                identity: Some(identity),
                ..
            } => identity.correlate(sessions),
        }
    }
}

impl FileIdentity {
    fn from_import(row: &Value) -> Option<Self> {
        Some(Self {
            hash: full_hash(&row["downloadId"])?.to_owned(),
            basename: basename(&row["data"]["droppedPath"])?.to_owned(),
        })
    }

    fn matches(&self, row: &Value) -> bool {
        full_hash(&row["hash"]).is_some_and(|hash| hash.eq_ignore_ascii_case(&self.hash))
            && basename(&row["path"]) == Some(self.basename.as_str())
    }

    fn correlate(&self, sessions: &Value) -> Result<Value> {
        let open = sessions["open"].as_array().ok_or(INVALID)?;
        let closed = sessions["closed"].as_array().ok_or(INVALID)?;
        if closed.len() > CLOSED_LIMIT || !open.iter().chain(closed).all(Value::is_object) {
            return Err(INVALID);
        }
        let mut file_index = None;
        let mut open_count = 0;
        let mut closed_count = 0;
        let mut confirmed = 0;
        let mut failed_reads = Some(0_u64);
        let mut sessions_with_failed_reads = 0;
        let mut dead_swarm = 0;
        for (is_open, rows) in [(true, open), (false, closed)] {
            for row in rows.iter().filter(|row| self.matches(row)) {
                let Some(index) = number(&row["file_index"]).filter(|index| *index != 0) else {
                    return Ok(json!({"status": "ambiguous"}));
                };
                if file_index.is_some_and(|prior| prior != index) {
                    return Ok(json!({"status": "ambiguous"}));
                }
                file_index = Some(index);
                open_count += usize::from(is_open);
                closed_count += usize::from(!is_open);
                confirmed += usize::from(row["confirmed"] == true);
                dead_swarm += usize::from(!is_open && row["outcome"] == "dead_swarm");
                let failures = number(&row["failed_reads"]);
                sessions_with_failed_reads += usize::from(failures.is_some_and(|count| count > 0));
                failed_reads = failed_reads.and_then(|sum| sum.checked_add(failures?));
            }
        }
        if file_index.is_none() {
            return Ok(json!({"status": "no_matching_session"}));
        }
        Ok(json!({
            "status": "matched", "open": open_count, "closed": closed_count, "confirmed": confirmed,
            "failed_reads": failed_reads, "sessions_with_failed_reads": sessions_with_failed_reads,
            "dead_swarm": dead_swarm,
        }))
    }
}

fn full_hash(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|hash| hash.len() == 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn basename(value: &Value) -> Option<&str> {
    let path = value.as_str()?;
    if path.len() > 4096 || path.chars().any(char::is_control) {
        return None;
    }
    let basename = path.rsplit('/').next()?;
    (!matches!(basename, "" | "." | "..") && basename.len() <= 255).then_some(basename)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";
    const OTHER_HASH: &str = "abcdef0123456789abcdef0123456789abcdef01";

    fn history(records: Value, total: usize) -> Value {
        json!({"page":1,"pageSize":10,"totalRecords":total,"records":records})
    }

    fn import_row() -> Value {
        json!({"eventType":"downloadFolderImported","episodeId":42,"downloadId":HASH.to_uppercase(),
            "date":"2026-03-26T14:00:00Z","sourceTitle":"private source title",
            "data":{"fileId":"813","droppedPath":"/private/staging/original.mkv"}})
    }

    #[test]
    fn matches_the_current_file_not_the_newest_import_or_a_neighboring_episode() {
        let response = history(
            json!([
                {"eventType":"downloadFolderImported","episodeId":42,"data":{"fileId":"999"}},
                {"eventType":"downloadFolderImported","episodeId":41,"data":{"fileId":"813"}},
                {"eventType":"grabbed","episodeId":42,"data":{"fileId":"813"}},
                import_row(),
            ]),
            21,
        );
        let current = find_current(&response, App::Sonarr, 42, 813).unwrap();
        assert_eq!(
            current.report(),
            json!({
                "status":"matched","date":"2026-03-26T14:00:00Z","scanned":4,"total":21,"truncated":true,
            })
        );
        assert_eq!(
            find_current(&response, App::Sonarr, 42, 500)
                .unwrap()
                .report()["status"],
            "not_in_sample"
        );
        let movie = history(
            json!([{
                "eventType":"downloadFolderImported","movieId":42,
                "data":{"fileId":813,"droppedPath":"/private/staging/original.mkv"},
            }]),
            1,
        );
        assert_eq!(
            find_current(&movie, App::Radarr, 42, 813).unwrap().report()["status"],
            "matched"
        );
        assert_eq!(
            find_current(&movie, App::Sonarr, 42, 813).unwrap().report()["status"],
            "not_in_sample"
        );
    }

    #[test]
    fn correlation_counts_only_sessions_matching_the_full_hash_and_basename() {
        let current =
            find_current(&history(json!([import_row()]), 1), App::Sonarr, 42, 813).unwrap();
        let sessions = json!({"open":[{
            "hash":HASH,"path":"/another/private/root/original.mkv","file_index":2,
            "confirmed":true,"failed_reads":2,"private_key":"secret",
        },{
            "hash":OTHER_HASH,"path":"/another/private/root/original.mkv","file_index":3,
            "confirmed":true,"failed_reads":40,
        }],"closed":[{
            "hash":HASH,"path":"/another/private/root/original.mkv","file_index":2,
            "confirmed":false,"failed_reads":3,"outcome":"dead_swarm",
        },{
            "hash":HASH,"path":"/another/private/root/other.mkv","file_index":3,
            "confirmed":true,"failed_reads":40,"outcome":"dead_swarm",
        }]});
        let evidence = current.correlate(&sessions).unwrap();
        assert_eq!(
            evidence,
            json!({
                "status":"matched","open":1,"closed":1,"confirmed":1,"failed_reads":5,
                "sessions_with_failed_reads":2,"dead_swarm":1,
            })
        );
        for value in [HASH, "private", "original.mkv", "secret"] {
            assert!(!evidence.to_string().contains(value));
            assert!(!current.report().to_string().contains(value));
        }
    }

    #[test]
    fn conflicts_and_missing_evidence_are_explicit() {
        let response = history(json!([import_row(), import_row()]), 2);
        let duplicate = find_current(&response, App::Sonarr, 42, 813).unwrap();
        assert_eq!(duplicate.report()["status"], "ambiguous");
        assert_eq!(
            duplicate.correlate(&Value::Null).unwrap(),
            json!({"status":"ambiguous"})
        );

        let response = history(json!([import_row()]), 1);
        let current = find_current(&response, App::Sonarr, 42, 813).unwrap();
        let sessions = json!({"open":[],"closed":[
            {"hash":HASH,"path":"/root/original.mkv","file_index":1},
            {"hash":HASH,"path":"/root/original.mkv","file_index":2},
        ]});
        assert_eq!(
            current.correlate(&sessions).unwrap(),
            json!({"status":"ambiguous"})
        );
        let unknown_index =
            json!({"open":[],"closed":[{"hash":HASH,"path":"/root/original.mkv","file_index":0}]});
        assert_eq!(
            current.correlate(&unknown_index).unwrap(),
            json!({"status":"ambiguous"})
        );
        assert_eq!(
            current.correlate(&json!({"open":[],"closed":[]})).unwrap(),
            json!({"status":"no_matching_session"})
        );
        assert_eq!(current.correlate(&json!({"open":[]})), Err(INVALID));

        let mut bad_hash = import_row();
        bad_hash["downloadId"] = json!("01234567");
        let current = find_current(&history(json!([bad_hash]), 1), App::Sonarr, 42, 813).unwrap();
        assert_eq!(
            current.correlate(&sessions).unwrap(),
            json!({"status":"import_identity_unavailable"})
        );
    }

    #[test]
    fn does_not_claim_absence_beyond_the_bounded_import_page() {
        let mut rows = vec![json!({"eventType":"grabbed"}); HISTORY_LIMIT];
        rows.push(import_row());
        let total = rows.len();
        let response = history(json!(rows), total);
        let current = find_current(&response, App::Sonarr, 42, 813).unwrap();
        assert_eq!(
            current.report(),
            json!({
                "status":"not_in_sample","date":null,"scanned":HISTORY_LIMIT,"total":total,"truncated":true,
            })
        );
    }
}
