//! Write one reviewed macOS skill, keeping a rollback copy through verification.
use anyhow::{Context, Result, ensure};
use std::{
    ffi::{CStr, CString},
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
};

pub const LIMIT: u64 = 256 * 1024;
const NAME: &CStr = c"SKILL.md";

fn owned(m: &Metadata) -> bool {
    // SAFETY: geteuid has no preconditions.
    m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o7022 == 0
}

pub fn directory(path: &Path) -> Result<File> {
    let dir = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(path)?;
    let m = dir.metadata()?;
    ensure!(owned(&m) && m.is_dir(), "untrusted skill directory");
    Ok(dir)
}

fn regular(m: &Metadata) -> bool {
    owned(m) && m.is_file() && m.nlink() == 1 && m.len() <= LIMIT
}

pub fn text(path: &Path) -> Result<String> {
    ensure!(
        regular(&path.symlink_metadata()?),
        "untrusted or oversized file"
    );
    let f = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(path)?;
    ensure!(regular(&f.metadata()?), "unexpected skill file");
    let mut output = String::new();
    f.take(LIMIT + 1).read_to_string(&mut output)?;
    ensure!(
        output.len() <= LIMIT as usize && !output.contains('\0'),
        "unexpected skill size or encoding"
    );
    Ok(output)
}
fn open(dir: &File, name: &CStr, create: bool) -> io::Result<File> {
    let flags = libc::O_CLOEXEC
        | libc::O_NOFOLLOW
        | libc::O_NONBLOCK
        | if create {
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL
        } else {
            libc::O_RDONLY
        };
    // SAFETY: both handles are borrowed for the call, the leaf is NUL terminated
    // and O_EXCL prevents reuse of an unexpected staging file.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, 0o600 as libc::c_int) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a new descriptor owned by this File.
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

fn matches(f: &File, expected: &[u8]) -> Result<bool> {
    let m = f.metadata()?;
    if !regular(&m) || m.len() != expected.len() as u64 {
        return Ok(false);
    }
    let mut b = vec![0; expected.len()];
    f.read_exact_at(&mut b, 0)?;
    Ok(b == expected && f.metadata()?.len() == m.len())
}
fn swap(dir: &File, temp: &CStr) -> io::Result<()> {
    let fd = dir.as_raw_fd();
    // SAFETY: fixed, single-component names relative to one open directory.
    let rc = unsafe { libc::renameatx_np(fd, temp.as_ptr(), fd, NAME.as_ptr(), libc::RENAME_SWAP) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
fn discard(dir: &File, temp: &CStr, m: &Metadata) -> Result<()> {
    ensure!(
        same(m, &open(dir, temp, false)?.metadata()?),
        "staged file changed, retained for review"
    );
    // SAFETY: the leaf is private, checked by inode and bound to the directory fd.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), temp.as_ptr(), 0) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
struct LockedFile(File);
impl Drop for LockedFile {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
pub fn replace(folder: &Path, before: &str, after: &str) -> Result<()> {
    ensure!(
        after.len() <= LIMIT as usize,
        "result exceeds the file size limit"
    );
    let dir = directory(folder)?;
    let old_file = open(&dir, NAME, false)?;
    old_file.try_lock().context("skill busy")?;
    let old = LockedFile(old_file);
    let m = old.0.metadata()?;
    ensure!(
        m.mode() & 0o200 != 0 && matches(&old.0, before.as_bytes())?,
        "file changed since preview or read-only"
    );
    let name = CString::new(format!(".agent-wake-{}", uuid::Uuid::new_v4()))?;
    let new_file = open(&dir, &name, true)?;
    let n = new_file.metadata()?;
    let mut new: Option<LockedFile> = None;
    let staged = (|| -> Result<()> {
        new_file.try_lock()?;
        let locked = new.insert(LockedFile(new_file));
        locked.0.write_all(after.as_bytes())?;
        // Preserve access control entries and extended attributes but use the new modification time.
        // SAFETY: valid distinct descriptors, null requests a temporary copyfile state.
        let rc = unsafe {
            libc::fcopyfile(
                old.0.as_raw_fd(),
                locked.0.as_raw_fd(),
                std::ptr::null_mut(),
                libc::COPYFILE_ACL | libc::COPYFILE_XATTR,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error().into());
        }
        locked
            .0
            .set_permissions(fs::Permissions::from_mode(m.mode() & 0o777))?;
        locked.0.sync_all()?;
        ensure!(
            m.gid() == locked.0.metadata()?.gid() && matches(&locked.0, after.as_bytes())?,
            "staged skill differs"
        );
        ensure!(
            same(&m, &open(&dir, NAME, false)?.metadata()?)
                && same(&n, &open(&dir, &name, false)?.metadata()?)
                && matches(&old.0, before.as_bytes())?,
            "skill changed, preserving edits"
        );
        swap(&dir, &name)?;
        Ok(())
    })();
    if let Err(error) = staged {
        discard(&dir, &name, &n)?;
        return Err(error);
    }
    let new = new.expect("staged lock initialized");
    // The swap keeps the previous entry. Only discard it after checking both
    // identities, both byte streams and the parent. Preserve any competing edit.
    let ours = |leaf: &CStr, meta: &Metadata| {
        open(&dir, leaf, false)
            .and_then(|f| f.metadata())
            .is_ok_and(|v| same(&v, meta))
    };
    let ok = ours(NAME, &n)
        && ours(&name, &m)
        && matches(&old.0, before.as_bytes()).unwrap_or(false)
        && matches(&new.0, after.as_bytes()).unwrap_or(false)
        && directory(folder).is_ok_and(|f| {
            f.metadata()
                .and_then(|a| dir.metadata().map(|b| same(&a, &b)))
                .unwrap_or(false)
        });
    if !ok {
        if ours(NAME, &n) && matches(&new.0, after.as_bytes()).unwrap_or(false) {
            swap(&dir, &name)?;
            discard(&dir, &name, &n)?;
            anyhow::bail!("conflict, previous entry restored")
        }
        anyhow::bail!(
            "concurrent update, original retained as {}",
            name.to_string_lossy()
        )
    }
    discard(&dir, &name, &m)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changed_after_scan_is_never_replaced() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let target = base.join("SKILL.md");
        fs::write(&target, "user changed this")?;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600))?;
        assert!(replace(&base, "earlier version", "generated").is_err());
        assert_eq!(fs::read_to_string(&target)?, "user changed this");
        let held = File::open(&target)?;
        held.try_lock()?;
        assert!(replace(&base, "user changed this", "generated").is_err());
        held.unlock()?;
        drop(held);
        replace(&base, "user changed this", "integrated")?;
        assert_eq!(text(&target)?, "integrated");
        assert_eq!(fs::metadata(&target)?.mode() & 0o777, 0o600);
        assert_eq!(fs::read_dir(base)?.count(), 1);
        Ok(())
    }
}
