//! Optional single-message delivery on top of a bounded, deduplicated batch.
//! Queue only local row references and the hash already used by the cursor.
//! The high-water mark never moves backwards, even for late Mail labels.
use super::*;
use std::collections::VecDeque;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Queue {
    pending: VecDeque<(i64, String)>,
}

fn digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

impl Queue {
    pub fn validate(&self, job: &Job) -> Result<()> {
        ensure!(
            job.source.messages(),
            "--per-message requires whatsapp, beeper, beeper-requests, mail or mail-set"
        );
        let c = &job.cursor;
        ensure!(
            c.matches.len() <= 1
                && c.recent.len() + self.pending.len() <= 128
                && (self.pending.is_empty() || c.matches.len() == 1)
                && self
                    .pending
                    .iter()
                    .all(|(id, key)| *id > 0 && *id <= c.position && digest(key)),
            "invalid message queue"
        );
        Ok(())
    }

    pub fn next_message(&mut self, cursor: &mut Cursor) -> bool {
        let Some((id, hash)) = self.pending.pop_front() else {
            return false;
        };
        cursor.matches.push(id);
        cursor.last = Some(hash.clone());
        cursor.recent.push(hash);
        true
    }
}

impl Job {
    /// Split once, under the same atomic commit as the observed cursor.
    /// This also lets a handler opt in after processing only the first row
    /// of an ordinary batch. No finish-and-register gap or cursor rewind.
    pub(super) fn split_batch(&mut self) -> Result<()> {
        ensure!(
            self.source.messages(),
            "--per-message requires whatsapp, beeper, beeper-requests, mail or mail-set"
        );
        let c = &mut self.cursor;
        let n = c.matches.len();
        let size = c.recent.len();
        ensure!(
            (1..=128).contains(&n)
                && n <= size
                && size <= 128
                && c.matches.iter().all(|&id| id > 0 && id <= c.position)
                && c.recent[size - n..].iter().all(|s| digest(s)),
            "message references missing or inconsistent"
        );
        let queue = self.delivery.get_or_insert_with(Queue::default);
        if n == 1 {
            return Ok(());
        }
        ensure!(queue.pending.is_empty(), "previous batch is still pending");
        let later = c.recent.drain(size - n + 1..);
        // Do not retain references to messages past the requested boundary.
        let remaining = self
            .stop_after
            .map_or(usize::MAX, |n| n.saturating_sub(self.generation) as usize);
        queue
            .pending
            .extend(c.matches.drain(1..).zip(later).take(remaining));
        c.last = c.recent.last().cloned();
        Ok(())
    }
}
