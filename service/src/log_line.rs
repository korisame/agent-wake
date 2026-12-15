//! A bounded, read-only watch for a public marker in an append-only local log.
//! Keep the path, file identity, byte offset and hashes. Never copy log text
//! into a watch, a diagnostic, a client prompt or the dashboard.
use crate::sources::{Cursor, fingerprint};
use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, Metadata},
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    path::PathBuf,
};

const BACKLOG: u64 = 8 * 1024 * 1024;
const LINE: usize = 64 * 1024;
const ANCHOR: usize = 128;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, ValueEnum)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Exact,
    Prefix,
    Suffix,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Marker {
    bytes: usize,
    sha256: [u8; 32],
}

fn parse_marker(value: &str) -> Result<Marker, String> {
    if !(1..=512).contains(&value.len())
        || value.trim().is_empty()
        || value.chars().any(char::is_control)
    {
        return Err("use 1 to 512 bytes of public text on one line".into());
    }
    Ok(Marker {
        bytes: value.len(),
        sha256: Sha256::digest(value.as_bytes()).into(),
    })
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Args)]
#[serde(deny_unknown_fields)]
pub struct LogLine {
    /// Existing, append-only regular file owned by this user.
    pub path: PathBuf,
    /// Public, case-sensitive text. Never supply a secret on a command line.
    #[arg(long="text", value_name="TEXT", value_parser=parse_marker)]
    marker: Marker,
    /// Which part of a complete new line to compare. No patterns.
    #[arg(long="match", value_enum, default_value_t=Mode::Exact)]
    mode: Mode,
}

fn identity(m: &Metadata) -> Result<String> {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    ensure!(
        m.is_file() && m.nlink() == 1 && m.uid() == uid && m.mode() & 0o022 == 0,
        "use a regular, single-link log owned by you and writable only by you"
    );
    Ok(fingerprint(&format!(
        "log-v1/{}/{}/{:?}",
        m.dev(),
        m.ino(),
        m.created()?
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    )))
}

// A small continuity check also detects many truncate-and-refill cases with
// unchanged file identity. It is not an integrity proof for a mutable file.
fn boundary(file: &File, offset: u64) -> Result<(String, bool)> {
    let size = offset.min(ANCHOR as u64) as usize;
    let mut bytes = [0; ANCHOR];
    let tail = &mut bytes[..size];
    file.read_exact_at(tail, offset - size as u64)?;
    Ok((
        hex::encode(Sha256::digest(&*tail)),
        offset == 0 || tail.last() == Some(&b'\n'),
    ))
}

impl LogLine {
    pub fn normalize(&mut self) -> Result<()> {
        ensure!(
            self.path.symlink_metadata()?.is_file(),
            "use an existing regular log"
        );
        self.path = self.path.canonicalize()?;
        self.validate()
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.path.is_absolute()
                && self.path.file_name().is_some()
                && (1..=512).contains(&self.marker.bytes),
            "invalid log selector"
        );
        Ok(())
    }

    fn open(&self) -> Result<(File, String, u64)> {
        self.validate()?;
        let bound = identity(&self.path.symlink_metadata()?)?;
        let file = File::options()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(&self.path)?;
        let meta = file.metadata()?;
        ensure!(
            identity(&meta)? == bound && self.path.canonicalize()? == self.path,
            "log path changed"
        );
        Ok((file, bound, meta.len()))
    }

    pub fn snapshot(&self) -> Result<Cursor> {
        let (file, binding, offset) = self.open()?;
        Ok(Cursor {
            position: offset.try_into()?,
            binding,
            stamp: boundary(&file, offset)?.0,
            ..Default::default()
        })
    }

    fn accepts(&self, line: &[u8]) -> bool {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let len = self.marker.bytes;
        if line.len() < len {
            return false;
        }
        let candidate = match self.mode {
            Mode::Exact if line.len() != len => return false,
            Mode::Exact | Mode::Prefix => &line[..len],
            Mode::Suffix => &line[line.len() - len..],
        };
        Sha256::digest(candidate)[..] == self.marker.sha256
    }

    pub fn check(&self, cursor: &mut Cursor) -> Result<bool> {
        let (file, bound, end) = self.open()?;
        let start = u64::try_from(cursor.position)?;
        ensure!(
            cursor.binding == bound && end >= start,
            "log was replaced or truncated"
        );
        let (old, aligned) = boundary(&file, start)?;
        ensure!(old == cursor.stamp, "log checkpoint changed");
        ensure!(
            end - start <= BACKLOG,
            "log backlog exceeds 8 MiB, review before registering again"
        );
        if start == end {
            return Ok(false);
        }

        let mut offset = start;
        let mut consumed = start;
        let mut skip = !aligned;
        let mut line = Vec::new();
        let mut block = [0; 16384];
        let mut hit = false;
        'scan: while offset < end {
            let size = (end - offset).min(block.len() as u64) as usize;
            file.read_exact_at(&mut block[..size], offset)?;
            for part in block[..size].split_inclusive(|b| *b == b'\n') {
                offset += part.len() as u64;
                let body = part.strip_suffix(b"\n");
                let chunk = body.unwrap_or(part);
                skip |= line.len() + chunk.len() > LINE;
                if !skip {
                    line.extend_from_slice(chunk);
                }
                if body.is_some() {
                    consumed = offset;
                    if !skip && self.accepts(&line) {
                        hit = true;
                        break 'scan;
                    }
                    line.clear();
                    skip = false;
                }
            }
        }
        // An old partial line can never qualify, nor can an oversized line.
        // For a short new partial line, leave the cursor at its first byte.
        if skip {
            consumed = offset;
        }
        let (stamp, _) = boundary(&file, consumed)?;
        ensure!(
            identity(&self.path.symlink_metadata()?)? == bound
                && file.metadata()?.len() >= end
                && boundary(&file, start)?.0 == old,
            "log changed while reading"
        );
        cursor.position = consumed.try_into().context("log offset too large")?;
        cursor.stamp = stamp;
        Ok(hit)
    }
}
