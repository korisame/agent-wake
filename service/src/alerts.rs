//! Best-effort hints for a single application or an installed Safari web app.
//! macOS has no public cross-app delivery stream. This optional, schema-bound
//! reader selects UUIDs and dates only. Never select a notification payload.
use crate::sources::{Cursor, fingerprint, read_db};
use anyhow::{Context, Result, ensure};
use core_foundation::{
    base::{CFType, TCFType},
    data::CFData,
    dictionary::CFDictionary,
    propertylist::{self, CFPropertyList},
    string::CFString,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const INDEX: &str = "Library/Group Containers/group.com.apple.usernoted/db2/db";
const EPOCH: i64 = 978307200;
pub fn path(home: &Path) -> PathBuf {
    home.join(INDEX)
}

#[derive(clap::Args, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alert {
    /// Exact .app path, bundle ID or shortcut (telegram, telegram-lite, outlook, whatsapp).
    #[arg(long)]
    pub app: String,
    #[arg(skip)]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub instagram: bool,
}

fn field(dict: &CFDictionary, key: &str) -> Option<String> {
    let name = CFString::new(key);
    let raw = dict.find(name.as_CFTypeRef())?;
    // SAFETY: values are CF property list objects retained by the live dictionary.
    let value = unsafe { CFType::wrap_under_get_rule(*raw) };
    value.downcast::<CFString>().map(|s| s.to_string())
}
pub(crate) fn identify(app: &Path) -> Result<(String, bool)> {
    ensure!(
        app.extension().is_some_and(|v| v == "app") && app.is_dir(),
        "choose an installed .app"
    );
    let info = app.join("Contents/Info.plist");
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(info)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= 1024 * 1024,
        "invalid app manifest"
    );
    let mut data = Vec::new();
    file.take(1024 * 1024 + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 == meta.len(), "app manifest changed");
    let (ptr, _) = propertylist::create_with_data(
        CFData::from_buffer(&data),
        propertylist::kCFPropertyListImmutable,
    )
    .map_err(|_| anyhow::anyhow!("unreadable app manifest"))?;
    // SAFETY: the successful Create call returns one owned CF property list.
    let root = unsafe { CFPropertyList::wrap_under_create_rule(ptr) };
    let dict = root
        .downcast::<CFDictionary>()
        .context("invalid app manifest")?;
    let bundle = field(&dict, "CFBundleIdentifier")
        .context("missing bundle identity")?
        .to_ascii_lowercase();
    let instagram = bundle.starts_with("com.apple.safari.webapp.")
        && field(&dict, "WKManifestURL").is_some_and(|url| {
            url.starts_with("https://www.instagram.com/")
                || url.starts_with("https://instagram.com/")
        });
    Ok((bundle, instagram))
}

impl Alert {
    pub fn normalize(&mut self) -> Result<()> {
        let (app, instagram) = if self.app.contains('/')
            || self.app.ends_with(".app") && Path::new(&self.app).is_dir()
        {
            identify(Path::new(&self.app))?
        } else {
            let app = match self.app.to_ascii_lowercase().as_str() {
                "telegram" => "ru.keepcoder.telegram".to_owned(),
                "telegram-lite" => "org.telegram.desktop".to_owned(),
                "outlook" => "com.microsoft.outlook".to_owned(),
                "whatsapp" => "net.whatsapp.whatsapp".to_owned(),
                other => other.to_owned(),
            };
            (app, false)
        };
        self.app = app;
        self.instagram = instagram;
        self.validate()
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.app.len() <= 255
                && self.app.contains('.')
                && self.app.split('.').all(|s| !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')),
            "expected an exact bundle identifier or installed .app"
        );
        Ok(())
    }

    fn open(&self, home: &Path) -> Result<(Connection, String, Option<i64>)> {
        self.validate()?;
        let file = path(&home.canonicalize()?);
        ensure!(
            file.canonicalize()
                .context("macOS delivery index unavailable")?
                == file,
            "linked delivery index"
        );
        let meta = fs::symlink_metadata(&file)?;
        let db = read_db(&file)?;
        db.execute_batch("BEGIN")?;
        let (count, id): (i64, Option<i64>) = db.query_row(
            "SELECT count(*),max(app_id) FROM app WHERE identifier=?1 COLLATE NOCASE",
            [&self.app],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        ensure!(
            count <= 1 && id.is_none_or(|n| n > 0),
            "ambiguous application in delivery index"
        );
        let actual = fs::symlink_metadata(&file)?;
        ensure!(
            (meta.dev(), meta.ino()) == (actual.dev(), actual.ino()),
            "delivery index changed"
        );
        Ok((
            db,
            fingerprint(&format!(
                "alerts-v1/{}:{}:{}",
                meta.dev(),
                meta.ino(),
                self.app
            )),
            id,
        ))
    }
    fn recent(db: &Connection, id: Option<i64>, since: i64) -> Result<Vec<(i64, String)>> {
        let mut statement = db.prepare(
            "SELECT CAST(delivered_date*1000000 AS INTEGER),hex(uuid) FROM record
             WHERE app_id=?1 AND delivered_date>0 AND delivered_date>=?2 AND length(uuid)=16
             ORDER BY delivered_date DESC,rec_id DESC LIMIT 128",
        )?;
        let mut rows = statement
            .query_map(params![id, since], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.reverse();
        Ok(rows)
    }

    pub fn inspect(&self, home: &Path) -> Result<serde_json::Value> {
        let (db, _, id) = self.open(home)?;
        let rows = Self::recent(&db, id, 0)?;
        let last = rows.last().map(|(ts, _)| ts / 1_000_000 + EPOCH);
        Ok(
            serde_json::json!({"registered":id.is_some(),"recent_deliveries":rows.len(),
            "sample_limit":128,"last_delivery":last,"instagram_web_app":self.instagram}),
        )
    }

    pub fn snapshot(&self, home: &Path) -> Result<Cursor> {
        let (db, stamp, id) = self.open(home)?;
        let mut cur = Cursor {
            binding: id.unwrap_or_default().to_string(),
            stamp,
            ..Default::default()
        };
        let recent = Self::recent(&db, id, 0)?;
        if let Some((time, _)) = recent.last() {
            cur.observe(*time, recent);
            cur.matches.clear();
        }
        Ok(cur)
    }
    pub fn check(&self, home: &Path, cur: &mut Cursor, since: i64) -> Result<bool> {
        let (db, key, id) = self.open(home)?;
        ensure!(
            key == cur.stamp
                && (cur.binding == "0" || id.is_some_and(|n| n.to_string() == cur.binding)),
            "application or delivery index changed"
        );
        if cur.binding == "0"
            && let Some(id) = id
        {
            cur.binding = id.to_string();
        }
        // A withdrawn banner, row-ID reuse or re-presentation of a known UUID
        // cannot turn history into a new delivery. A burst is one review hint.
        let floor = since.saturating_sub(EPOCH).max(0);
        let mut rows = Self::recent(&db, id, floor)?;
        rows.retain(|(time, _)| *time >= cur.position);
        match rows.last() {
            Some((time, _)) => Ok(cur.observe(*time, rows)),
            None => Ok(false),
        }
    }
}
