//! Tail one explicitly selected local JSONL stream. Discard processed text and
//! keep only the file identity, complete-record byte offset and small metadata.
//! Never decode half a record or seek beyond a captured snapshot.
use crate::sources::Cursor;
use anyhow::{Result, ensure};
use serde::de::DeserializeOwned;
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

fn open(p: &Path) -> Result<(File, String, i64)> {
    let f = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(p)?;
    let m = f.metadata()?;
    // SAFETY: geteuid has no preconditions.
    ensure!(
        m.is_file()
            && m.nlink() == 1
            && m.uid() == unsafe { libc::geteuid() }
            && m.mode() & 0o022 == 0,
        "unsafe agent transcript"
    );
    Ok((
        f,
        format!("{}:{}", m.dev(), m.ino()),
        i64::try_from(m.len())?,
    ))
}
pub fn snapshot(file: &Path, binding: String) -> Result<Cursor> {
    let (f, stamp, position) = open(file)?;
    // Include a record whose write straddles registration. The normal case
    // needs just the last byte, even when the file is several GiB.
    let mut start = position as u64;
    let mut buf = [0; 8192];
    let mut chunk = 1;
    while start > 0 {
        let n = std::cmp::min(chunk, start as usize);
        f.read_exact_at(&mut buf[..n], start - n as u64)?;
        start -= n as u64;
        if let Some(i) = buf[..n].iter().rposition(|&b| b == b'\n') {
            start += (i + 1) as u64;
            break;
        }
        chunk = buf.len();
    }
    Ok(Cursor {
        position: start as i64,
        stamp,
        binding,
        ..Default::default()
    })
}

// Large transcript records can include screenshots or long responses. Stream
// those through Serde's ignored fields instead of dropping a terminal event.
// Positional reads avoid moving the buffered scan's shared file offset.
pub(crate) enum Entry<'a> {
    Inline(&'a [u8]),
    Long {
        file: &'a File,
        offset: u64,
        len: u64,
    },
}
struct Segment<'a>(&'a File, u64);
impl Read for Segment<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.read_at(buf, self.1)?;
        if n == 0 && !buf.is_empty() {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        self.1 += n as u64;
        Ok(n)
    }
}
impl Entry<'_> {
    pub fn maybe_has(&self, key: &[u8]) -> bool {
        match self {
            Self::Inline(bytes) => bytes.windows(key.len()).any(|w| w == key),
            Self::Long { .. } => true,
        }
    }
    pub fn decode<T: DeserializeOwned>(self) -> Result<Option<T>> {
        let record = match self {
            Self::Inline(bytes) => serde_json::from_slice(bytes),
            Self::Long { file, offset, len } => {
                serde_json::from_reader(BufReader::new(Segment(file, offset).take(len)))
            }
        };
        match record {
            Ok(data) => Ok(Some(data)),
            Err(e) if e.is_io() => Err(e.into()),
            Err(_) => Ok(None),
        }
    }
}
pub fn follow(
    file: &Path,
    cur: &mut Cursor,
    limit: usize,
    mut observe: impl FnMut(Entry<'_>, &mut Cursor) -> Result<bool>,
) -> Result<bool> {
    let (mut f, stamp, end) = open(file)?;
    ensure!(
        stamp == cur.stamp && cur.position >= 0 && end >= cur.position,
        "agent transcript replaced or truncated"
    );
    if end == cur.position {
        return Ok(false);
    }
    f.seek(SeekFrom::Start(cur.position as u64))?;
    let mut reader = BufReader::new((&f).take((end - cur.position) as u64));
    let mut line = Vec::new();
    while cur.position < end {
        line.clear();
        let size = reader
            .by_ref()
            .take((limit + 1) as u64)
            .read_until(b'\n', &mut line)?;
        ensure!(size > 0, "transcript truncated during read");
        let entry = if line.last() == Some(&b'\n') {
            cur.position += size as i64;
            Entry::Inline(&line)
        } else if size > limit {
            let bytes = size + reader.skip_until(b'\n')?;
            let next = cur.position + bytes as i64;
            if next == end {
                let mut b = [0];
                f.read_exact_at(&mut b, (end - 1) as u64)?;
                if b[0] != b'\n' {
                    break;
                }
            }
            ensure!(
                next > cur.position + size as i64 && next <= end,
                "transcript truncated during read"
            );
            let offset = cur.position as u64;
            cur.position = next;
            Entry::Long {
                file: &f,
                offset,
                len: bytes as u64,
            }
        } else {
            break;
        };
        if observe(entry, cur)? {
            return Ok(true);
        }
    }
    Ok(false)
}
