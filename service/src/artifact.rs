//! Hold incomplete file candidates in memory. An idle path has no timer.
//! The durable cursor changes only when the quiet interval has elapsed.
//! After a restart a surviving candidate must pass the full interval again.
use super::*;

struct Candidate {
    generation: u32,
    stamp: String,
    ready_at: Instant,
    rejected: bool,
}

#[derive(Default)]
pub(super) struct Candidates {
    pending: HashMap<String, Candidate>,
    arrivals: agent_wake::arrival::Tracker,
    wake_at: Option<Instant>,
}

impl Candidates {
    pub fn begin(&mut self, jobs: &[Job]) {
        self.wake_at = None;
        self.pending.retain(|id, entry| {
            jobs.iter().any(|j| {
                j.id == *id && j.generation == entry.generation && j.phase.active() && !j.emitted
            })
        });
    }

    pub fn check(&mut self, store: &Store, j: &mut Job) -> Result<bool> {
        if !matches!(&j.source, Source::Artifact { .. }) {
            return j
                .source
                .check(&store.home, &mut j.cursor, j.since, j.emitted);
        }
        self.artifact(
            (&j.id, j.generation),
            &store.home,
            &j.source,
            &mut j.cursor,
            || {
                Ok(listener::stopping()
                    || j.until.is_some_and(|t| t <= super::now())
                    || !store.path(&j.id, true).try_exists()?)
            },
        )
    }

    pub fn artifact(
        &mut self,
        (id, generation): (&str, u32),
        home: &Path,
        source: &Source,
        cursor: &mut Cursor,
        cancelled: impl FnMut() -> Result<bool>,
    ) -> Result<bool> {
        let Source::Artifact { quiet_ms, .. } = source else {
            bail!("expected artifact");
        };
        let mut next = cursor.clone();
        let changed = source.check(home, &mut next, 0, false);
        if !matches!(changed, Ok(true)) {
            self.pending.remove(id);
            return changed;
        }
        let now = Instant::now();
        if self.ready(
            id,
            generation,
            &next.stamp,
            now,
            Duration::from_millis(u64::from(*quiet_ms)),
        ) {
            if !source.verify_digest(&next, cancelled)? {
                if let Some(candidate) = self.pending.get_mut(id) {
                    candidate.rejected = true;
                }
                return Ok(false);
            }
            *cursor = next;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    // Only used by single-source host and foreground readers. A directory
    // never causes a full scan on unrelated shared listener activity.
    pub fn arrival(
        &mut self,
        rule: &agent_wake::arrival::Arrival,
        generation: u32,
        cursor: &mut Cursor,
        events: &mut Events,
    ) -> Result<bool> {
        let (matched, next) = self.arrivals.check(rule, generation, cursor, events)?;
        self.wake_at = next;
        Ok(matched)
    }

    pub fn begin_foreground(&mut self) {
        self.wake_at = None;
    }

    fn ready(
        &mut self,
        id: &str,
        generation: u32,
        stamp: &str,
        now: Instant,
        quiet: Duration,
    ) -> bool {
        let c = self
            .pending
            .entry(id.to_owned())
            .or_insert_with(|| Candidate {
                generation,
                stamp: stamp.to_owned(),
                ready_at: now + quiet,
                rejected: false,
            });
        if c.stamp != stamp || c.generation != generation {
            c.generation = generation;
            c.stamp = stamp.to_owned();
            c.ready_at = now + quiet;
            c.rejected = false;
        }
        if c.rejected {
            return false;
        }
        if now >= c.ready_at {
            return true;
        }
        self.wake_at = Some(
            self.wake_at
                .map_or(c.ready_at, |prior| prior.min(c.ready_at)),
        );
        false
    }

    pub fn timeout(&self, outer: Duration) -> Duration {
        self.wake_at.map_or(outer, |at| {
            outer.min(at.saturating_duration_since(Instant::now()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unrelated_activity_does_not_postpone_readiness_and_changes_reset_it() {
        let mut c = Candidates::default();
        let t = Instant::now();
        let tick = Duration::from_secs(1);
        let quiet = tick * 3;
        assert_eq!(c.timeout(tick * 9), tick * 9);
        assert!(!c.ready("x", 1, "a", t, quiet));
        assert!(!c.ready("x", 1, "a", t + tick, quiet));
        assert!(c.ready("x", 1, "a", t + quiet, quiet));
        assert!(!c.ready("x", 1, "b", t + quiet, quiet));
        assert!(!c.ready("x", 1, "b", t + quiet + tick, quiet));
        assert!(c.ready("x", 1, "b", t + quiet * 2, quiet));
        assert!(!c.ready("x", 2, "b", t + quiet * 2, quiet));
        c.begin(&[]);
        assert!(c.pending.is_empty());
        assert_eq!(c.timeout(tick * 9), tick * 9);
    }
}
