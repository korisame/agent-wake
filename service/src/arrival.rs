//! One new file in a small, non-recursive drop folder. The saved baseline
//! contains object fingerprints only. An in-progress file has its own timer
//! and vnode subscription, so a busy writer cannot starve another arrival.
use crate::{
    events::Events,
    sources::{Cursor, file_stamp, fingerprint},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const ENTRIES: usize = 4096;
const MATCHES: usize = 256;
const PENDING: usize = 64;
const PARTIAL: &[&str] = &[
    "part",
    "partial",
    "download",
    "crdownload",
    "opdownload",
    "filepart",
    "icloud",
    "tmp",
    "temp",
    "swp",
];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, clap::Args)]
pub struct Arrival {
    /// Existing folder. Only its immediate children are considered.
    pub directory: PathBuf,
    /// One final extension such as pdf or csv. ASCII, case-insensitive.
    #[arg(long)]
    pub extension: String,
    /// Optional exact, case-sensitive filename prefix. No patterns.
    #[arg(long)]
    pub prefix: Option<String>,
    /// Optionally require an exact byte count.
    #[arg(long, value_parser=clap::value_parser!(u64).range(1..))]
    pub bytes: Option<u64>,
    /// Quiet interval for each candidate, in milliseconds.
    #[arg(long, default_value_t=1000, value_parser=clap::value_parser!(u32).range(100..=600_000))]
    pub quiet_ms: u32,
}

struct Item {
    path: PathBuf,
    stamp: String,
    length: u64,
}
type Inventory = BTreeMap<String, Item>;

fn directory_id(path: &Path) -> Result<String> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_dir() && path.canonicalize()? == path,
        "arrival folder moved or linked"
    );
    Ok(format!("{}:{}", m.dev(), m.ino()))
}

fn regular(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.nlink() == 1 => Ok(Some(m)),
        Ok(_) => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn key(m: &fs::Metadata) -> String {
    // In-place edits or renaming within the selector leave the object intact.
    fingerprint(&format!("arrival-v1/{}/{}", m.dev(), m.ino()))
}

impl Arrival {
    pub fn normalize(&mut self) -> Result<()> {
        ensure!(
            fs::symlink_metadata(&self.directory)?.is_dir(),
            "use an existing unlinked folder"
        );
        self.directory = self.directory.canonicalize()?;
        if let Some(s) = self.extension.strip_prefix('.') {
            self.extension = s.to_owned();
        }
        self.extension.make_ascii_lowercase();
        self.validate()
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.directory.is_absolute() && self.directory.parent().is_some(),
            "expected a dedicated folder"
        );
        ensure!(
            (1..=16).contains(&self.extension.len())
                && self
                    .extension
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                && !PARTIAL.contains(&self.extension.as_str()),
            "use one final file extension, for example csv or pdf"
        );
        if let Some(s) = &self.prefix {
            ensure!(
                (1..=128).contains(&s.len())
                    && !s.starts_with('.')
                    && !s.starts_with("~$")
                    && !s.chars().any(|c| c.is_control() || "/\\*?[]".contains(c)),
                "use a literal visible filename prefix"
            );
        }
        ensure!(
            (100..=600_000).contains(&self.quiet_ms) && self.bytes != Some(0),
            "invalid arrival bounds"
        );
        Ok(())
    }
    pub fn same_selector(&self, other: &Self) -> bool {
        self.directory == other.directory
            && self.extension == other.extension
            && self.prefix == other.prefix
            && self.bytes == other.bytes
    }

    fn selected(&self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        if name.starts_with('.')
            || name.starts_with("~$")
            || name.chars().any(char::is_control)
            || self.prefix.as_deref().is_some_and(|p| !name.starts_with(p))
        {
            return false;
        }
        path.extension()
            .and_then(|v| v.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(&self.extension))
    }

    fn scan(&self, binding: &str, active: Option<(&Cursor, &mut Events)>) -> Result<Inventory> {
        ensure!(
            directory_id(&self.directory)? == binding,
            "arrival folder replaced"
        );
        let mut live = active;
        if let Some((_, ev)) = &mut live {
            ev.watch(&self.directory)?;
        }
        let mut files = Inventory::new();
        let mut pending = 0;
        for (i, entry) in fs::read_dir(&self.directory)?.enumerate() {
            ensure!(i < ENTRIES, "use a drop folder with at most 4096 entries");
            let path = entry?.path();
            if !self.selected(&path) {
                continue;
            }
            let Some(mut m) = regular(&path)? else {
                continue;
            };
            let id = key(&m);
            if let Some((cur, ev)) = &mut live
                && !cur.recent.contains(&id)
            {
                pending += 1;
                ensure!(pending <= PENDING, "more than 64 pending arrivals");
                // A directory notification alone won't catch an empty file
                // subsequently filled in place. Re-stat after subscribing.
                if let Err(e) = ev.watch(&path) {
                    if e.downcast_ref::<io::Error>()
                        .is_some_and(|err| err.kind() == io::ErrorKind::NotFound)
                    {
                        continue;
                    }
                    return Err(e);
                }
                let Some(after) = regular(&path)? else {
                    continue;
                };
                if key(&after) != id {
                    continue;
                }
                m = after;
            }
            ensure!(
                files.len() < MATCHES,
                "use a narrower prefix, at most 256 matching files"
            );
            let item = Item {
                path,
                length: m.len(),
                stamp: fingerprint(&file_stamp(&m, true)),
            };
            files.insert(id, item);
        }
        ensure!(
            directory_id(&self.directory)? == binding,
            "arrival folder changed while scanning"
        );
        Ok(files)
    }

    pub fn snapshot(&self) -> Result<Cursor> {
        self.validate()?;
        let binding = directory_id(&self.directory)?;
        let recent = self.scan(&binding, None)?.into_keys().collect();
        Ok(Cursor {
            binding,
            recent,
            ..Default::default()
        })
    }

    /// Resolve only the original, still-unchanged match, on explicit request.
    pub fn resolve(&self, cur: &Cursor) -> Result<PathBuf> {
        let key = cur.last.as_ref().context("missing arrival")?;
        let mut files = self.scan(&cur.binding, None)?;
        let file = files
            .remove(key)
            .filter(|f| f.stamp == cur.stamp)
            .context("arrival changed or missing, review the folder")?;
        Ok(file.path)
    }
}

#[derive(Default)]
pub struct Tracker {
    waiting: BTreeMap<String, (String, Instant)>,
    generation: u32,
}

impl Tracker {
    /// Used by a private per-watch reader and by listen. No idle timer.
    pub fn check(
        &mut self,
        rule: &Arrival,
        generation: u32,
        cur: &mut Cursor,
        ev: &mut Events,
    ) -> Result<(bool, Option<Instant>)> {
        if self.generation != generation {
            self.waiting.clear();
            self.generation = generation;
        }
        let files = match rule.scan(&cur.binding, Some((cur, ev))) {
            Ok(files) => files,
            Err(error) => {
                self.waiting.clear();
                return Err(error);
            }
        };
        let now = Instant::now();
        let next = now + Duration::from_millis(rule.quiet_ms.into());
        let known: HashSet<_> = cur.recent.iter().collect();
        self.waiting
            .retain(|id, (stamp, _)| files.get(id).is_some_and(|file| &file.stamp == stamp));
        for (id, file) in &files {
            if !known.contains(id) && file.length > 0 && rule.bytes.is_none_or(|n| n == file.length)
            {
                self.waiting
                    .entry(id.clone())
                    .or_insert_with(|| (file.stamp.clone(), next));
            }
        }
        let Some((id, (stamp, ready))) = self.waiting.iter().min_by_key(|(_, (_, time))| time)
        else {
            return Ok((false, None));
        };
        if *ready > now {
            return Ok((false, Some(*ready)));
        }
        // Keep other new objects eligible for the next generation. No paths
        // or filenames are written to the receipt.
        cur.last = Some(id.clone());
        cur.stamp.clone_from(stamp);
        cur.recent = files
            .keys()
            .filter(|k| *k == id || known.contains(*k))
            .cloned()
            .collect();
        self.waiting.clear();
        Ok((true, None))
    }
}
