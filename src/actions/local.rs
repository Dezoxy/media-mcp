use super::{
    Result,
    engine::now,
    journal::{Journal, State},
};
use std::io::{self, BufRead, IsTerminal, Read, Write};

pub(super) fn review(id: &str, resolve: bool) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("local review requires an interactive terminal");
    }
    let (base, settings, _) = super::load()?;
    if !resolve && settings.approval != super::Approval::Local {
        return Err("local approval disabled for this policy");
    }
    let dir = base.join(
        settings
            .state_dir
            .ok_or("missing private state directory")?,
    );
    let journal = Journal::open(&dir, false)?;
    let record = journal.get(id, now()?)?;
    let command = if resolve {
        if !matches!(
            record.state,
            State::Accepted | State::Running | State::Unknown
        ) {
            return Err("action is not awaiting reconciliation");
        }
        println!(
            "Check the provider independently. Closing an unresolved item permits a new proposal and does not undo, repeat or verify it."
        );
        "resolve"
    } else {
        if record.state != State::Pending {
            return Err("action is not pending");
        }
        super::restricted::require_current_plan(record.spec, &record.scope)?;
        "approve"
    };
    let summary =
        serde_json::to_string_pretty(&record.describe()?).map_err(|_| "invalid approval record")?;
    println!("{summary}");
    println!("Times are Unix seconds. Confirm only after checking this exact scope.");
    print!("Type {command} {id} to confirm or press Enter to cancel: ");
    io::stdout().flush().map_err(|_| "terminal unavailable")?;
    let mut line = String::new();
    io::stdin()
        .lock()
        .take(64)
        .read_line(&mut line)
        .map_err(|_| "terminal unavailable")?;
    if line != format!("{command} {id}\n") {
        return Err("cancelled");
    }
    if resolve {
        journal.resolve(id, now()?)?;
    } else {
        journal.approve(id, now()?)?;
    }
    println!("Recorded. No provider request sent.");
    Ok(())
}
