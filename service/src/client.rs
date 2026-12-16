use super::*;
use sha2::{Digest, Sha256};
use sources::read_db;
use std::io::{Read, Seek, Write};

// A clean install never starts a GUI app or executes a discovered script.
// Integrators can opt in to an existing lease manager per client. Both the
// private configuration and the exact installed script are checked on use.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Hook {
    script: PathBuf,
    sha256: String,
    #[serde(skip)]
    source: Vec<u8>,
}
impl Hook {
    fn open(path: &Path, public: bool, max: u64) -> Result<Vec<u8>> {
        ensure!(
            path.canonicalize()? == path,
            "noncanonical client helper path"
        );
        let file = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let m = file.metadata()?;
        // SAFETY: geteuid has no preconditions.
        ensure!(
            m.is_file()
                && m.nlink() == 1
                && m.uid() == unsafe { libc::geteuid() }
                && m.mode() & if public { 0o022 } else { 0o077 } == 0
                && (1..=max).contains(&m.len()),
            "unsafe client integration"
        );
        let mut bytes = Vec::new();
        file.take(max + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 == m.len(),
            "client integration changed during read"
        );
        Ok(bytes)
    }
    fn load(app: App, home: &Path) -> Result<Option<Self>> {
        let path = home
            .join("Library/Application Support/Agent Wake")
            .join(match app {
                App::Mail => "mail-lifecycle.json",
                App::Beeper => "beeper-lifecycle.json",
            });
        if path
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(None);
        }
        let mut hook: Self = serde_json::from_slice(&Self::open(&path, false, 8192)?)?;
        ensure!(
            hook.script.starts_with(home) && hook.script.extension().is_some_and(|s| s == "py"),
            "invalid lifecycle script"
        );
        let bytes = Self::open(&hook.script, true, 1_048_576)?;
        ensure!(
            hex::encode(Sha256::digest(&bytes)) == hook.sha256,
            "review changed lifecycle script"
        );
        hook.source = bytes;
        Ok(Some(hook))
    }
    fn command(&self, app: App, home: &Path) -> Result<Command> {
        // Execute only the reviewed bytes. Reopening the path from the
        // interpreter would allow a rename after the digest check.
        let mut input = tempfile::tempfile()?;
        input.write_all(&self.source)?;
        input.rewind()?;
        let mut c = Command::new(deadline::path()?);
        c.env_clear()
            .env("HOME", home)
            .current_dir(home)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin")
            .envs(
                ["USER", "LOGNAME", "TMPDIR", "LANG", "LC_ALL"]
                    .iter()
                    .filter_map(|&k| std::env::var_os(k).map(|v| (k, v))),
            )
            .stdin(input)
            .args(["-k", "3", "100", "/usr/bin/python3", "-I", "-S", "-c",
                "import sys; sys.argv.pop(0); __file__ = sys.argv[0]; exec(compile(sys.stdin.buffer.read(), __file__, 'exec'))"])
            .arg(&self.script);
        if app == App::Mail {
            c.args(["--app", "mail"]);
        }
        Ok(c)
    }
}
pub(super) fn configured(app: App, home: &Path) -> Result<bool> {
    Hook::load(app, home).map(|p| p.is_some())
}
pub(super) trait ClientAccess: Sized {
    fn acquire(self, home: &Path) -> Result<Lease>;
}
impl ClientAccess for App {
    fn acquire(self, home: &Path) -> Result<Lease> {
        let Some(hook) = Hook::load(self, home)? else {
            return Lease::running(self, home, String::new(), None);
        };
        let mut cmd = hook.command(self, home)?;
        cmd.args(["begin", "--holder", &std::process::id().to_string()]);
        if self == Self::Mail {
            cmd.args(["--operation", "read"]);
        }
        let r = cmd.output()?;
        ensure!(r.status.success(), "could not acquire {self:?} session");
        let token = String::from_utf8(r.stdout)?.trim().to_owned();
        ensure!(
            (1..=128).contains(&token.len()) && token.bytes().all(|c| c.is_ascii_hexdigit()),
            "invalid lifecycle response"
        );
        Lease::running(self, home, token, Some(hook))
    }
}
impl Lease {
    fn running(app: App, home: &Path, token: String, hook: Option<Hook>) -> Result<Self> {
        let mut l = Lease {
            home: home.to_owned(),
            app,
            token,
            hook,
            pid: 0,
            birth: 0,
        };
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() }.to_string();
        let mut pg = Command::new("/usr/bin/pgrep");
        pg.args(["-u", &uid]);
        match app {
            App::Beeper => pg.args([
                "-fx",
                "/Applications/Beeper Desktop.app/Contents/MacOS/Beeper Desktop",
            ]),
            App::Mail => pg.args(["-x", "Mail"]),
        };
        let out = pg.output()?;
        l.pid = std::str::from_utf8(&out.stdout)?
            .trim()
            .parse()
            .context("missing or ambiguous app process")?;
        l.birth = recovery::birth(u32::try_from(l.pid)?)?;
        Ok(l)
    }
    pub fn alive(&self, ev: &Events) -> bool {
        ev.process(self.pid).is_ok()
            && u32::try_from(self.pid)
                .ok()
                .and_then(|pid| recovery::birth(pid).ok())
                == Some(self.birth)
    }
}
pub struct Lease {
    home: PathBuf,
    app: App,
    hook: Option<Hook>,
    token: String,
    pub pid: usize,
    birth: u64,
}
impl Drop for Lease {
    fn drop(&mut self) {
        let Some(hook) = self.hook.as_ref() else {
            return;
        };
        if Hook::load(self.app, &self.home).ok().flatten().as_ref() != Some(hook)
            || !hook
                .command(self.app, &self.home)
                .and_then(|mut c| Ok(c.args(["end", &self.token]).output()?))
                .is_ok_and(|r| r.status.success())
        {
            eprintln!("lifecycle release failed for {:?}", self.app)
        }
    }
}

pub fn mail_ref(home: &Path, row: i64) -> Result<()> {
    let _lease = App::Mail.acquire(home)?;
    let db = read_db(&App::Mail.db(home))?;
    db.execute_batch("BEGIN")?;
    let refs=db.query_row("SELECT b.rowid,b.url,m.conversation_id FROM messages m JOIN mailboxes b ON b.rowid=m.mailbox WHERE m.rowid=?1 AND m.deleted=0",[row],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?)))?;
    let labels = if db.table_exists(None, "labels")? {
        let mut stmt = db.prepare(
            "SELECT b.rowid FROM labels l JOIN mailboxes b ON b.rowid=l.mailbox_id
        WHERE l.message_id=?1 AND b.source=?2 ORDER BY b.rowid",
        )?;
        stmt.query_map(rusqlite::params![row, refs.0], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    output!(
        "{}",
        serde_json::json!({"mailbox":refs.0,"url":refs.1,"conversation":refs.2,"labels":labels})
    );
    Ok(())
}
pub fn mailboxes(home: &Path) -> Result<()> {
    let _lease = App::Mail.acquire(home)?;
    let db = read_db(&App::Mail.db(home))?;
    let mut s=db.prepare("SELECT rowid, url FROM mailboxes WHERE url LIKE 'imap://%' OR url LIKE 'ews://%' ORDER BY url")?;
    for row in s.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
        let (id, url) = row?;
        output!("{id}\t{url}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_script_requires_an_explicit_private_pin_and_runs_only_approved_bytes() -> Result<()> {
        let d = tempfile::tempdir()?;
        let home = d.path().canonicalize()?;
        let state = Store::new(home.clone())?;
        let script = home.join("example.py");
        let authorized = b"import sys\nprint(__file__, sys.argv[1:])\n";
        fs::write(&script, authorized)?;
        assert!(!configured(App::Mail, &home)?);
        let config = state.root.join("mail-lifecycle.json");
        let pin =
            serde_json::json!({"script":script, "sha256":hex::encode(Sha256::digest(authorized))});
        fs::write(&config, serde_json::to_vec(&pin)?)?;
        fs::set_permissions(&config, fs::Permissions::from_mode(0o644))?;
        assert!(Hook::load(App::Mail, &home).is_err());
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600))?;
        let hook = Hook::load(App::Mail, &home)?.unwrap();
        assert!(!configured(App::Beeper, &home)?);
        fs::write(&script, b"raise SystemExit(4)")?;
        assert!(Hook::load(App::Mail, &home).is_err());
        let out = hook.command(App::Mail, &home)?.arg("begin").output()?;
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8(out.stdout)?.trim(),
            format!("{} ['--app', 'mail', 'begin']", script.display())
        );
        fs::remove_file(&script)?;
        let other = home.join("other");
        fs::write(&other, authorized)?;
        std::os::unix::fs::symlink(&other, &script)?;
        assert!(Hook::load(App::Mail, &home).is_err());
        fs::remove_file(&script)?;
        fs::hard_link(&other, &script)?;
        assert!(Hook::load(App::Mail, &home).is_err());
        Ok(())
    }
}
