//! Classify reviewed Mail templates before any client turn can start.
//! Rules are scoped to a single watch and explicitly learned from prior
//! observations. Never persist message text, subjects or sender addresses here.
use crate::sources::{Cursor, Source, fingerprint};
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Quiet {
    rules: Vec<String>,
    pub skipped: u64,
    pub cycles: u32,
    recent: Vec<Decision>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Decision {
    at: u64,
    skipped: u16,
    forwarded: u16,
}

fn signature(from: &str, subject: &str, topic: bool) -> Option<String> {
    let (from, subject) = (from.trim(), subject.trim());
    if from.len() > 320
        || !from.contains('@')
        || from.chars().any(char::is_whitespace)
        || subject.len() > 2048
        || subject.is_empty()
        || subject.chars().any(char::is_control)
    {
        return None;
    }
    let label = if topic {
        let (prefix, suffix) = subject.split_once(':')?;
        if !(8..=64).contains(&prefix.len())
            || !prefix
                .chars()
                .all(|ch| ch.is_alphabetic() || matches!(ch, ' ' | '-' | '_'))
            || prefix.chars().filter(|c| c.is_alphabetic()).count() < 6
            || suffix.trim().is_empty()
        {
            return None;
        }
        prefix
    } else {
        subject
    };
    Some(fingerprint(&format!(
        "quiet-v1/{topic}/{}:{}:{}",
        from.len(),
        from.to_ascii_lowercase(),
        label
    )))
}
impl Quiet {
    pub fn count(&self) -> usize {
        self.rules.len()
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.rules.len() <= 32
                && self.rules.windows(2).all(|p| p[0] < p[1])
                && self.rules.iter().all(|s| s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
                && u64::from(self.cycles) <= self.skipped
                && self.recent.len() <= 16
                && self
                    .recent
                    .iter()
                    .all(|e| e.skipped > 0
                        && usize::from(e.skipped) + usize::from(e.forwarded) <= 128),
            "invalid routine event record"
        );
        Ok(())
    }
    /// A reader may append one audited decision, never rewrite policy or history.
    pub fn compatible(&self, prior: &Self, forwarded: usize) -> bool {
        if self == prior {
            return true;
        }
        let Some(last) = self.recent.last() else {
            return false;
        };
        if prior.rules.is_empty()
            || self.validate().is_err()
            || usize::from(last.forwarded) != forwarded
        {
            return false;
        }
        let mut expected = prior.clone();
        expected.record_at(usize::from(last.skipped), forwarded, last.at);
        self == &expected
    }
    pub fn clear(&mut self) {
        self.rules.clear()
    }
    pub(crate) fn matches(&self, from: &str, subject: &str) -> bool {
        [false, true].into_iter().any(|topic| {
            signature(from, subject, topic).is_some_and(|v| self.rules.binary_search(&v).is_ok())
        })
    }
    pub fn learn(
        &mut self,
        db: &Connection,
        source: &Source,
        cursor: &Cursor,
        since: i64,
        row: i64,
        topic: bool,
    ) -> Result<()> {
        let folders = crate::mail::Folders::bind(db, source)?;
        ensure!(
            row > 0
                && row <= cursor.position
                && cursor.binding == folders.binding
                && cursor.stamp == folders.stamp,
            "mail scope or checkpoint changed"
        );
        let (key, from, subject) = folders.reviewed(db, source, row, since)?;
        ensure!(
            cursor.recent.contains(&fingerprint(&key)),
            "row was not observed in this watch"
        );
        let key =
            signature(&from, &subject, topic).context("no suitable sender and subject template")?;
        if let Err(pos) = self.rules.binary_search(&key) {
            ensure!(self.rules.len() < 32, "routine rule limit reached");
            self.rules.insert(pos, key);
        }
        self.validate()
    }
    pub fn record(&mut self, skipped: usize, forwarded: usize) {
        self.record_at(
            skipped,
            forwarded,
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        );
    }
    fn record_at(&mut self, skipped: usize, forwarded: usize, at: u64) {
        debug_assert!(skipped > 0 && skipped + forwarded <= 128);
        self.skipped = self.skipped.saturating_add(skipped as u64);
        if forwarded == 0 {
            self.cycles = self.cycles.saturating_add(1)
        }
        if self.recent.len() == 16 {
            self.recent.remove(0);
        }
        self.recent.push(Decision {
            at,
            skipped: skipped as u16,
            forwarded: forwarded as u16,
        });
    }
    // Classify only after cross-folder deduplication. Keep every observed
    // identifier in the cursor even for mixed batches and quiet cycles.
    pub(crate) fn filter(&mut self, rows: &mut Vec<i64>, muted: &HashSet<i64>) -> bool {
        let before = rows.len();
        rows.retain(|id| !muted.contains(id));
        if before != rows.len() {
            self.record(before - rows.len(), rows.len());
        }
        !rows.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_sender_and_delimited_topics() {
        let from = "service@example.org";
        let topic = signature(from, "Daily summary: projects", true).unwrap();
        let exact = signature(from, "Settings updated", false).unwrap();
        let mut q = Quiet::default();
        q.rules.extend([topic, exact]);
        q.rules.sort();
        assert!(q.matches("Service@example.org", "Daily summary: other projects"));
        assert!(q.matches(from, "Settings updated"));
        for subject in [
            "Settings updated now",
            "daily summary: projects",
            "Daily summary:",
            "Re: Daily summary: projects",
            "Daily summary link: alert",
            "Daily summary:\nchanged",
        ] {
            assert!(!q.matches(from, subject));
        }
        assert!(!q.matches("client@example.org", "Daily summary: client update"));
        for bad in [
            "Ok: hi",
            "Case 4085: hi",
            "https://example.org",
            "A/B: hi",
            "No delimiter",
            "Account: ",
        ] {
            assert!(signature(from, bad, true).is_none());
        }
    }
    #[test]
    fn bounded_technical_record_has_no_content() {
        let mut q = Quiet::default();
        for _ in 0..40 {
            q.record(2, 0);
        }
        assert!(q.filter(&mut vec![1, 2], &HashSet::from([1])));
        assert_eq!((q.cycles, q.skipped, q.recent.len()), (40, 81, 16));
        q.validate().unwrap();
        let mut altered = q.clone();
        altered.rules.push("f".repeat(64));
        assert!(!altered.compatible(&q, 1));
        let mut next = altered.clone();
        next.record(2, 1);
        assert!(next.compatible(&altered, 1));
        assert!(!next.compatible(&altered, 0));
        next.cycles += 1;
        assert!(!next.compatible(&altered, 1));
        next.cycles -= 1;
        next.recent[1].at = 0;
        assert!(!next.compatible(&altered, 1));
    }
}
