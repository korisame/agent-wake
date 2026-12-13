//! Decide before dispatch. A desktop conversation never receives a turn for
//! a known routine batch. The state commit also acknowledges its generation.
use super::*;
use clap::Args;

#[derive(Args)]
pub struct Options {
    id: String,
    /// Current generation. Configuration never advances it.
    #[arg(long,value_parser=clap::value_parser!(u32).range(1..))]
    generation: u32,
    /// A reviewed Mail row. Match its exact sender and full subject. Repeatable.
    #[arg(long,value_parser=clap::value_parser!(i64).range(1..))]
    exact: Vec<i64>,
    /// A reviewed Mail row. Match its exact sender and fixed topic through the first colon.
    #[arg(long,value_parser=clap::value_parser!(i64).range(1..))]
    topic: Vec<i64>,
    /// Remove the watch's rules, keeping its limited count history.
    #[arg(long,conflicts_with_all=["exact","topic"])]
    clear: bool,
    /// Commit the reviewed change. Without this flag the command is read-only.
    #[arg(long)]
    apply: bool,
}
impl Job {
    pub fn validate_quiet(&self) -> Result<()> {
        let Some(policy) = &self.cursor.quiet else {
            return Ok(());
        };
        policy.validate()?;
        ensure!(
            self.target != Target::Wait
                && self.delivery.is_none()
                && self.stop_after.is_none()
                && (self.source.app() == Some(App::Mail)
                    || (matches!(self.source, Source::Signal { .. }) && policy.count() == 0)),
            "routine handling requires a recurring direct Mail or signal watch without counting"
        );
        Ok(())
    }

    pub fn advance_quiet(&mut self, before: &Cursor) -> Result<()> {
        let cycles = |c: &Cursor| c.quiet.as_ref().map_or(0, |v| v.cycles);
        if cycles(&self.cursor) == cycles(before) {
            return Ok(());
        }
        ensure!(
            cycles(before).checked_add(1) == Some(cycles(&self.cursor))
                && self.cursor.matches.is_empty()
                && !self.emitted,
            "invalid silent cycle"
        );
        self.validate_quiet()?;
        self.generation = self
            .generation
            .checked_add(1)
            .context("generation overflow")?;
        self.changed = now();
        Ok(())
    }
    pub fn routine_signal(&mut self) -> Result<()> {
        ensure!(
            self.phase == Phase::Armed
                && !self.emitted
                && matches!(self.source, Source::Signal { .. }),
            "signal not armed"
        );
        let before = self.cursor.clone();
        self.cursor
            .quiet
            .get_or_insert_with(Default::default)
            .record(1, 0);
        self.advance_quiet(&before)
    }
}

pub fn edit(store: &Store, opts: Options) -> Result<()> {
    let before = {
        let _lock = store.lock("state.lock")?;
        store.get(&opts.id)?
    };
    before.check_generation(Some(opts.generation))?;
    ensure!(
        before.source.app() == Some(App::Mail)
            && before.target != Target::Wait
            && before.delivery.is_none()
            && before.stop_after.is_none(),
        "use a recurring direct Mail watch without counting"
    );
    ensure!(
        ((before.phase == Phase::Armed && !before.emitted)
            || matches!(before.phase, Phase::Queued | Phase::Resumed))
            && before.until.is_none_or(|t| t > now()),
        "verify the active watch first"
    );
    let n = opts.exact.len() + opts.topic.len();
    ensure!(
        n <= 32 && (n > 0 || opts.clear || !opts.apply),
        "select 1..32 rows or --clear"
    );
    let mut after = before.clone();
    let mut policy = before.cursor.quiet.clone().unwrap_or_default();
    if opts.clear {
        policy.clear()
    }
    if n > 0 {
        // No state lock across the user's read-only Mail lookup.
        let mut db = sources::read_db(&App::Mail.db(&store.home))?;
        let tx = db.transaction()?;
        for (rows, topic) in [(&opts.exact, false), (&opts.topic, true)] {
            for &row in rows {
                policy.learn(
                    &tx,
                    &before.source,
                    &before.cursor,
                    before.since,
                    row,
                    topic,
                )?;
            }
        }
        tx.commit()?;
    }
    let total = policy.count();
    let skipped = policy.skipped;
    let cycles = policy.cycles;
    if total > 0 || skipped > 0 {
        after.cursor.quiet = Some(policy)
    } else {
        after.cursor.quiet = None
    }
    after.check_identity()?;
    let changed = before != after;
    if opts.apply && changed {
        let _lock = store.lock("state.lock")?;
        ensure!(
            store.get(&opts.id)? == before,
            "event or settings changed, inspect before applying"
        );
        ensure!(
            !before.runtime.bridge || !before.phase.active(),
            "edit the filter from the original active Mail host"
        );
        store.save(&after)?;
        ensure!(store.get(&opts.id)? == after, "configuration not confirmed");
    }
    output!(
        "{}",
        serde_json::json!({"id":opts.id,"generation":opts.generation,
        "applied":opts.apply&&changed,"preview":!opts.apply,"rules":total,"skipped":skipped,"cycles":cycles})
    );
    Ok(())
}
