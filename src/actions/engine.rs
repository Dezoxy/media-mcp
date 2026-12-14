use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::Semaphore, time::timeout};

use super::{
    Op, Result, Settings, Spec,
    client::Provider,
    journal::{Journal, Record, State},
    operation::{Outcome, Prepared},
};

fn fingerprint(hash: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(32);
    for byte in hash.iter().take(16) {
        let _ = write!(result, "{byte:02x}");
    }
    result
}

pub(super) fn now() -> Result<i64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .map_err(|_| "invalid system clock")
}

pub(super) struct Engine {
    approval: super::Approval,
    pub(super) candidates: super::download::Candidates,
    providers: BTreeMap<String, Provider>,
    allowed: Vec<Op>,
    journal: Arc<Journal>,
    policy: String,
    readiness_file: Option<std::path::PathBuf>,
    pub slots: Arc<Semaphore>,
    reads: Mutex<VecDeque<Instant>>,
}

impl Record {
    pub(super) fn legacy_recovery(&self) -> bool {
        super::restricted::legacy_scope(self.spec, &self.scope)
    }

    pub(super) fn review(&self) -> Result<super::Review> {
        super::restricted::require_current_plan(self.spec, &self.scope)?;
        Ok(super::Review {
            operation: self.spec.op.name().into(),
            target_id: self.spec.target,
            scope: self.spec.summary(&self.scope)?,
            risk: self.spec.op.risk().into(),
            impact: self.spec.impact().into(),
            expires_at: self.expires,
        })
    }

    pub fn describe(&self) -> Result<Value> {
        let impact = if self.legacy_recovery() {
            "Historical recovery action. Inspect the library entry and Arr record independently."
        } else {
            self.spec.impact()
        };
        Ok(json!({
            "plan_id":self.id,"state":self.state,"operation":self.spec.op.name(),
            "target_id":self.spec.target,"scope":self.spec.summary(&self.scope)?,
            "risk":self.spec.op.risk(),"impact":impact,
            "created_at":self.created,"expires_at":self.expires,"updated_at":self.updated,
            "job_id":self.job,"job_started_at":self.job_started_at,"result":self.note,
        }))
    }
}

impl Engine {
    pub fn open(
        base: &Path,
        settings: Settings,
        config: &str,
        allowed: Vec<Op>,
    ) -> Result<Arc<Self>> {
        let mut required: BTreeSet<_> = allowed.iter().map(|op| op.provider()).collect();
        for op in &allowed {
            match op {
                Op::Warm | Op::Evict | Op::Repair => {
                    required.extend(["sonarr", "radarr"]);
                }
                Op::ProbeEpisode | Op::ScrapeEpisode => {
                    required.insert("sonarr");
                }
                Op::ProbeMovie | Op::ScrapeMovie => {
                    required.insert("radarr");
                }
                _ => {}
            }
        }
        if settings
            .providers
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>()
            != required
        {
            return Err("configure only the providers required by the action allowlist");
        }
        let mut providers = BTreeMap::new();
        // Changes to the policy, origins or effective credentials invalidate old approvals.
        let mut policy = Sha256::new();
        policy.update(b"media-actions-v1");
        policy.update(Sha256::digest(config.as_bytes()));
        for (name, settings) in settings.providers {
            let client = Provider::new(base, settings, &name, &allowed)?;
            policy.update(Sha256::digest(client.token.as_bytes()));
            providers.insert(name, client);
        }
        let state = base.join(
            settings
                .state_dir
                .ok_or("missing private state directory")?,
        );
        let journal = Arc::new(Journal::open(&state, true)?);
        journal.maintain(now()?)?;
        let instance = Arc::new(Self {
            approval: settings.approval,
            candidates: Default::default(),
            providers,
            readiness_file: settings.readiness_file.map(|p| base.join(p)),
            allowed,
            journal,
            policy: fingerprint(&policy.finalize()),
            slots: Arc::new(Semaphore::new(4)),
            reads: Mutex::new(VecDeque::new()),
        });
        let owner = Arc::downgrade(&instance);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                let Some(engine) = owner.upgrade() else {
                    break;
                };
                if engine.db(|db, t| db.maintain(t)).await.is_err() {
                    eprintln!("media-mcp: action journal maintenance failed");
                }
            }
        });
        Ok(instance)
    }

    pub fn tokens(&self) -> impl Iterator<Item = &str> {
        self.providers.values().map(|p| p.token.as_str())
    }

    pub(super) fn allowed(&self, op: Op) -> bool {
        self.allowed.contains(&op)
    }

    pub fn provider(&self, name: &str) -> Result<&Provider> {
        self.providers.get(name).ok_or("provider disabled")
    }

    pub fn admit(&self) -> Result<()> {
        let mut reads = self.reads.lock().map_err(|_| "action limit unavailable")?;
        let at = Instant::now();
        while reads
            .front()
            .is_some_and(|t| at.duration_since(*t) >= Duration::from_secs(60))
        {
            reads.pop_front();
        }
        if reads.len() >= 60 {
            return Err("action request limit reached");
        }
        reads.push_back(at);
        Ok(())
    }

    // Never hold a SQLite transaction across an await or a provider request.
    async fn db<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Journal, i64) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let db = self.journal.clone();
        tokio::task::spawn_blocking(move || f(&db, now()?))
            .await
            .map_err(|_| "action journal unavailable")?
    }

    fn binding(&self, spec: Spec, prepared: &Prepared) -> Result<String> {
        let summary = spec.summary(&prepared.scope)?;
        let facts = serde_json::to_vec(&(
            spec.op.name(),
            spec.target,
            spec.param,
            spec.impact(),
            summary,
            &prepared.evidence,
        ))
        .map_err(|_| "invalid approval evidence")?;
        let digest = fingerprint(&Sha256::digest(facts));
        Ok(format!("{}{}", self.policy, digest))
    }

    fn check_readiness(&self, op: Op) -> Result<()> {
        if op.needs_readiness() {
            super::readiness::check(self.readiness_file.as_deref(), now()?, op)?;
        }
        Ok(())
    }

    pub async fn propose(&self, spec: Spec) -> Result<Value> {
        if !self.allowed(spec.op) {
            return Err("operation disabled");
        }
        if super::restricted::is_discovery(spec) {
            return super::restricted::discover(spec, self).await;
        }
        self.check_readiness(spec.op)?;
        let prepared = timeout(spec.op.preparation_timeout(), spec.prepare(self))
            .await
            .map_err(|_| "planning timed out")??;
        let binding = self.binding(spec, &prepared)?;
        // Selected titles are display-only. The journal stores numeric scope,
        // and the digest binds both names and the provider identity.
        let candidate = (spec.op == Op::PlexMatch)
            .then(|| json!({"title":prepared.evidence["target"]["name"],"year":prepared.evidence["target"]["year"]}));
        let record = self
            .db(move |db, t| db.propose(spec, &binding, &prepared.scope, t))
            .await?;
        let mut description = self.describe(&record)?;
        if let Some(candidate) = candidate {
            description["selected_candidate"] = candidate;
        }
        Ok(description)
    }

    fn describe(&self, record: &Record) -> Result<Value> {
        let mut result = record.describe()?;
        if self.approval == super::Approval::ChatGpt
            && record.state == State::Pending
            && !record.legacy_recovery()
        {
            result["review"] = json!(record.review()?);
        }
        Ok(result)
    }

    async fn load(&self, id: String) -> Result<Record> {
        let record = self.db(move |db, t| db.get(&id, t)).await?;
        if !self.allowed(record.spec.op) || !record.binding.starts_with(&self.policy) {
            return Err("action policy changed");
        }
        record.spec.summary(&record.scope)?;
        Ok(record)
    }

    pub async fn summary(&self) -> Result<Value> {
        self.db(|db, at| db.summary(at)).await
    }

    pub async fn follow_up(&self, id: String) -> Result<Value> {
        let record = self.load(id).await?;
        let mut report = super::followup::describe(&record)?;
        if self.approval == super::Approval::ChatGpt
            && record.state == State::Pending
            && !record.legacy_recovery()
        {
            report["owner_step"] = json!("chatgpt_review");
        }
        Ok(report)
    }

    pub async fn status(&self, id: String) -> Result<Value> {
        self.describe(&self.load(id).await?)
    }

    async fn finish(&self, record: Record, outcome: Outcome) -> Result<Value> {
        if record.state == outcome.state
            || (record.state == State::Unknown
                && !matches!(outcome.state, State::Verified | State::Failed))
        {
            return record.describe();
        }
        let save = move |db: &Journal, t| {
            db.finish(
                &record.id,
                record.state,
                outcome.state,
                outcome.job.map(|id| (id, outcome.job_started_at)),
                outcome.note,
                t,
            )
        };
        // Retry only the local compare-and-set. Never retry a provider submission.
        match self.db(save.clone()).await {
            Ok(saved) => saved.describe(),
            Err(_) if record.state == State::Dispatching => self
                .db(save)
                .await
                .map_err(
                    |_| "could not record outcome; restart and reconcile before further actions",
                )?
                .describe(),
            Err(error) => Err(error),
        }
    }

    pub fn check_binding(&self, record: &Record, prepared: &Prepared) -> Result<()> {
        if self.binding(record.spec, prepared)? != record.binding || prepared.scope != record.scope
        {
            return Err("approval evidence changed");
        }
        Ok(())
    }

    async fn recheck(&self, record: &Record) -> Result<Prepared> {
        let prepared = record.spec.prepare(self).await?;
        self.check_binding(record, &prepared)?;
        self.check_readiness(record.spec.op)?;
        Ok(prepared)
    }

    pub async fn execute(&self, id: String, review: Option<super::Review>) -> Result<Value> {
        let plan = self.load(id.clone()).await?;
        let record = match (self.approval, review) {
            (super::Approval::Local, None) if plan.state == State::Approved => {
                self.db(move |db, t| db.claim(&id, t)).await?
            }
            (super::Approval::Local, _) => return Err("action requires fresh local approval"),
            (super::Approval::ChatGpt, Some(review)) => {
                self.db(move |db, t| db.claim_reviewed(&id, t, Some(&review)))
                    .await?
            }
            _ => return Err("missing chat review"),
        };
        let fresh = timeout(record.spec.op.preparation_timeout(), self.recheck(&record)).await;
        let result = match fresh {
            Ok(Ok(prepared))
                if now().is_ok_and(|at| at >= record.created && at < record.expires) =>
            {
                match timeout(
                    record.spec.op.submission_timeout(),
                    record.spec.dispatch(self, prepared),
                )
                .await
                {
                    Ok(Ok(outcome)) => outcome,
                    _ => Outcome::new(State::Unknown, "submission_unconfirmed"),
                }
            }
            _ => Outcome::new(State::Stale, "revalidation_failed"),
        };
        let read_back = record.spec.op.read_back() && result.state == State::Accepted;
        let mut result = result;
        let delivery = result.delivery.take();
        let mut saved = self.finish(record, result).await?;
        if saved["state"] == "verified"
            && let Some(delivery) = delivery
        {
            saved["delivery"] = delivery;
        }
        // Persist the provider acknowledgment before an independent read.
        if read_back && let Ok(observed) = self.verify(plan.id).await {
            return Ok(observed);
        }
        Ok(saved)
    }

    pub async fn verify(&self, id: String) -> Result<Value> {
        let record = self.load(id).await?;
        if !matches!(
            record.state,
            State::Unknown | State::Running | State::Accepted
        ) {
            return record.describe();
        }
        let deadline = if matches!(record.spec.op, Op::ScrapeMovie | Op::ScrapeEpisode) {
            Duration::from_secs(55)
        } else {
            Duration::from_secs(15)
        };
        let result = timeout(deadline, record.spec.verify(self, &record))
            .await
            .map_err(|_| "verification timed out")??;
        self.finish(record, result).await
    }
}
