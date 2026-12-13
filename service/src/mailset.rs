//! Folder groups are bound to one synced account at registration and on every read.
//! No message body or attachment is selected. SQLite sees only bound parameters.
use anyhow::{Result, ensure};
use clap::Args;
use serde::{Deserialize, Serialize};

#[derive(Args, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailSet {
    /// Comma-separated Apple Mail row IDs from mailboxes, all in the same account.
    #[arg(long, value_delimiter = ',', required = true)]
    pub mailboxes: Vec<i64>,
    #[arg(long)]
    pub from: Vec<String>,
    /// Exact sender domain, including child domains.
    #[arg(long)]
    pub domain: Vec<String>,
    #[arg(long)]
    pub conversation: Vec<i64>,
    /// Case-insensitive literal subject fragment (SQLite ASCII case folding).
    #[arg(long)]
    pub subject: Vec<String>,
    /// Own addresses and other exact senders to ignore, even on a subject match.
    #[arg(long)]
    pub exclude_from: Vec<String>,
    /// Optional maximum quiet time between local reads, only for an explicit interval.
    #[arg(long)]
    pub reconcile_seconds: Option<u32>,
}
fn canonical(v: &mut Vec<String>) -> Result<()> {
    for s in &mut *v {
        *s = s.trim().to_ascii_lowercase();
        ensure!(
            !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control),
            "invalid mail selector"
        );
    }
    v.sort();
    v.dedup();
    ensure!(v.len() <= 32, "too many mail selectors");
    Ok(())
}
impl MailSet {
    pub fn normalize(&mut self) -> Result<()> {
        self.mailboxes.sort();
        self.mailboxes.dedup();
        self.conversation.sort();
        self.conversation.dedup();
        ensure!(
            (1..=64).contains(&self.mailboxes.len()) && self.mailboxes[0] > 0,
            "one account, 1..64 folders required"
        );
        ensure!(
            self.conversation.len() <= 32 && !self.conversation.contains(&0),
            "invalid conversation"
        );
        for list in [
            &mut self.from,
            &mut self.domain,
            &mut self.subject,
            &mut self.exclude_from,
        ] {
            canonical(list)?
        }
        for address in self.from.iter().chain(&self.exclude_from) {
            ensure!(
                address
                    .split_once('@')
                    .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('@'))
                    && !address.contains(' '),
                "invalid address"
            );
        }
        for d in &self.domain {
            ensure!(
                d.contains('.')
                    && d.split('.').all(|s| !s.is_empty()
                        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')),
                "invalid domain"
            );
        }
        ensure!(
            self.subject.iter().all(|s| s.chars().count() >= 5),
            "subject fragment too short"
        );
        ensure!(
            !self.from.is_empty()
                || !self.domain.is_empty()
                || !self.conversation.is_empty()
                || !self.subject.is_empty(),
            "at least one positive selector required"
        );
        ensure!(
            self.reconcile_seconds
                .is_none_or(|n| (60..=86400).contains(&n)),
            "invalid reconciliation interval"
        );
        Ok(())
    }
}
