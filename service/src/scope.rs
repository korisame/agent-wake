//! Immutable, caller-selected local observations. No consumer polls a source,
//! advances a cursor or owns the underlying watches. A single state lock covers
//! the snapshot and every subscription, including already matched slots.
use super::{Events, Phase, Source, Store, Target, uuid};
use agent_wake::turn::Ending;
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::str::FromStr;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, clap::ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Any,
    All,
}

#[derive(Clone)]
pub(super) struct Member {
    id: String,
    generation: u32,
}
impl FromStr for Member {
    type Err = anyhow::Error;
    fn from_str(raw: &str) -> Result<Self> {
        let (id, number) = raw.split_once('@').context("use ID@GEN")?;
        let generation = number.parse::<u32>()?;
        ensure!(
            generation > 0 && generation.to_string() == number,
            "positive decimal generation required"
        );
        Ok(Self {
            id: uuid(id)?,
            generation,
        })
    }
}

// The desktop can queue a skill while a foreground command still owns the
// turn. Observe the pinned receipts on the same kqueue as Beeper. Never
// consume the receipt, dispatch a second turn or infer delivery from a row.
pub(super) fn queued_replies(
    store: &Store,
    account: &str,
    members: Vec<Member>,
) -> Result<impl FnMut(&mut Events) -> Result<Vec<usize>>> {
    let session = uuid(&std::env::var("CODEX_THREAD_ID").context("Codex session required")?)?;
    let mut ids = HashSet::new();
    ensure!(
        (1..=64).contains(&members.len()) && members.iter().all(|m| ids.insert(&m.id)),
        "provide 1 to 64 distinct reply watches"
    );
    Ok(move |events: &mut Events| {
        let _guard = store.lock("state.lock")?;
        let mut queued = Vec::new();
        for (i, member) in members.iter().enumerate() {
            let slot = i + 1;
            let job = store
                .observed_locked(&member.id, events)
                .with_context(|| format!("unavailable reply slot {slot}"))?;
            ensure!(
                job.target == Target::Codex
                    && job.session == session
                    && job.generation == member.generation
                    && matches!(&job.source, Source::Beeper { account: bound, .. } if bound == account),
                "wrong binding or generation for reply slot {slot}"
            );
            match job.phase {
                Phase::Queued if !job.cursor.matches.is_empty() => queued.push(slot),
                Phase::Starting
                | Phase::Armed
                | Phase::Retrying
                | Phase::Dispatching
                | Phase::Expired
                | Phase::Resumed => (),
                _ => anyhow::bail!("check reply slot {slot} before continuing"),
            }
        }
        Ok(queued)
    })
}

#[derive(clap::Args)]
pub(super) struct Group {
    /// Any match or every match. A blocked member always requires review.
    #[arg(long, value_enum)]
    mode: Mode,
    /// References from watch --target wait. Slot numbers start at 1.
    #[arg(required = true, value_name = "ID@GEN", num_args = 2..=64)]
    members: Vec<Member>,
}

pub(super) struct Scope {
    mode: Option<Mode>,
    members: Vec<Member>,
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum State {
    Pending,
    Matched,
    Expired,
    NeedsHost,
    Unavailable,
    Failed,
}
#[derive(Serialize)]
struct Observation {
    #[serde(skip_serializing_if = "Option::is_none")]
    slot: Option<usize>,
    generation: u32,
    state: State,
    ending: Option<Ending>,
}

impl Scope {
    pub fn one(id: String, generation: u32) -> Self {
        Self {
            mode: None,
            members: vec![Member { id, generation }],
        }
    }
    pub fn group(group: Group) -> Result<Self> {
        let mut ids = HashSet::new();
        ensure!(
            (2..=64).contains(&group.members.len())
                && group.members.iter().all(|m| ids.insert(&m.id)),
            "provide 2 to 64 distinct watch IDs"
        );
        Ok(Self {
            mode: Some(group.mode),
            members: group.members,
        })
    }

    pub fn validate(&self, store: &Store) -> Result<()> {
        let _guard = store.lock("state.lock")?;
        for (index, member) in self.members.iter().enumerate() {
            let j = store
                .get(&member.id)
                .with_context(|| format!("unknown slot {}", index + 1))?;
            ensure!(
                j.target == Target::Wait,
                "slot {} requires --target wait",
                index + 1
            );
            j.check_generation(Some(member.generation))?;
        }
        Ok(())
    }

    pub fn args(&self, seconds: u64) -> Value {
        if let Some(mode) = self.mode {
            let mut args = vec![
                json!("mcp-set"),
                json!("--mode"),
                json!(mode),
                json!("--timeout"),
                json!(seconds.to_string()),
            ];
            args.extend(
                self.members
                    .iter()
                    .map(|m| json!(format!("{}@{}", m.id, m.generation))),
            );
            Value::Array(args)
        } else {
            let m = &self.members[0];
            json!([
                "mcp",
                "--id",
                m.id,
                "--generation",
                m.generation.to_string(),
                "--timeout",
                seconds.to_string()
            ])
        }
    }

    /// Keep client-visible fields independent of the source and local identity.
    /// Once the caller has pinned the generation, rearm and removal are visible
    /// as unavailable, never as a result from a replacement generation.
    fn snapshot(&self, store: &Store, ev: &mut Events) -> Result<Vec<Observation>> {
        let _guard = store.lock("state.lock")?;
        let mut items = Vec::with_capacity(self.members.len());
        for (index, m) in self.members.iter().enumerate() {
            let (state, ending) = match store.observed_locked(&m.id, ev) {
                Ok(j) if j.generation == m.generation && j.target == Target::Wait => {
                    match j.phase {
                        // Keep the failed observation private and available for
                        // review even when another member is already matched.
                        Phase::Matched if j.stalled_counter() || j.interrupted_counter() => {
                            (State::Unavailable, None)
                        }
                        Phase::Matched => (State::Matched, j.cursor.ending),
                        Phase::NeedsHost => (State::NeedsHost, None),
                        Phase::Expired => (State::Expired, None),
                        Phase::Starting | Phase::Retrying | Phase::Armed => (State::Pending, None),
                        _ => (State::Failed, None),
                    }
                }
                _ => (State::Unavailable, None),
            };
            items.push(Observation {
                slot: self.mode.map(|_| index + 1),
                generation: m.generation,
                state,
                ending,
            });
        }
        Ok(items)
    }

    pub fn result(&self, store: &Store, ev: &mut Events, end: Instant) -> Result<Option<Value>> {
        let items = self.snapshot(store, ev)?;
        let Some(mode) = self.mode else {
            let item = &items[0];
            if item.state != State::Pending {
                return Ok(Some(json!(item)));
            }
            return Ok((Instant::now() >= end).then(|| {
                json!({
                    "state":"timeout","generation":item.generation,"ending":null
                })
            }));
        };
        let matched = items.iter().filter(|i| i.state == State::Matched).count();
        let wanted = match mode {
            Mode::Any => 1,
            Mode::All => items.len(),
        };
        let state = if items
            .iter()
            .any(|i| !matches!(i.state, State::Pending | State::Matched))
        {
            "blocked"
        } else if matched >= wanted {
            "matched"
        } else if Instant::now() >= end {
            "timeout"
        } else {
            return Ok(None);
        };
        Ok(Some(json!({"mode":mode,"state":state,"items":items})))
    }
    pub fn wait(self, store: &Store, timeout: Duration) -> Result<()> {
        let end = Instant::now() + timeout;
        self.validate(store)?;
        loop {
            let mut ev = Events::new()?;
            if let Some(report) = self.result(store, &mut ev, end)? {
                output!("{report}");
                ensure!(
                    report["state"] == "matched",
                    "wait set incomplete, no watches changed"
                );
                return Ok(());
            }
            ev.wait(end.saturating_duration_since(Instant::now()))?;
        }
    }
}
