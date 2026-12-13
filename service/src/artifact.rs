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
        let home = &store.home;
        let Source::Artifact { quiet_ms, .. } = &j.source else {
            return j.source.check(home, &mut j.cursor, j.since, j.emitted);
        };
        let mut next = j.cursor.clone();
        let changed = j.source.check(home, &mut next, j.since, false);
        if !matches!(changed, Ok(true)) {
            self.pending.remove(&j.id);
            return changed;
        }
        let now = Instant::now();
        if self.ready(
            &j.id,
            j.generation,
            &next.stamp,
            now,
            Duration::from_millis(u64::from(*quiet_ms)),
        ) {
            if matches!(
                j.source,
                Source::Artifact {
                    sha256: Some(_),
                    ..
                }
            ) {
                let control = store.path(&j.id, true);
                if !j.source.verify_digest(&next, || {
                    Ok(j.until.is_some_and(|t| t <= super::now()) || !control.try_exists()?)
                })? {
                    if let Some(candidate) = self.pending.get_mut(&j.id) {
                        candidate.rejected = true;
                    }
                    return Ok(false);
                }
            }
            j.cursor = next;
            Ok(true)
        } else {
            Ok(false)
        }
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
