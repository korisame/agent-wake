use agent_wake::alerts::Alert;
use anyhow::{Result, ensure};
use rusqlite::Connection;
use std::{fs, os::unix::fs::symlink, path::Path};
use support::{command, first, run};
mod support;

fn index(h: &Path) -> Result<Connection> {
    let path = agent_wake::alerts::path(h);
    fs::create_dir_all(path.parent().unwrap())?;
    let db = Connection::open(path)?;
    // Deliberately no content column. Selecting a title or body would fail.
    db.execute_batch("PRAGMA journal_mode=WAL;
        CREATE TABLE app(app_id INTEGER PRIMARY KEY,identifier TEXT);
        CREATE TABLE record(rec_id INTEGER PRIMARY KEY,app_id INTEGER,uuid BLOB,delivered_date REAL);
        INSERT INTO app VALUES(1,'com.microsoft.outlook'),(2,'org.telegram.desktop'),(3,'ru.keepcoder.telegram'),(4,'net.whatsapp.whatsapp');
        INSERT INTO record VALUES(1,1,randomblob(16),10.0);")?;
    Ok(db)
}
fn alert(name: &str) -> Result<Alert> {
    let mut a = Alert {
        app: name.to_string(),
        instagram: false,
    };
    a.normalize()?;
    Ok(a)
}
#[test]
fn verified_application_only_no_notification_content() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let h = temp.path();
    let db = index(h)?;
    for name in ["outlook", "telegram-lite", "telegram", "whatsapp"] {
        ensure!(alert(name)?.inspect(h)?["registered"] == true);
    }
    let app = alert("Outlook")?;
    let mut c = app.snapshot(h)?;
    let state = c.clone();
    ensure!(c.matches.is_empty() && !app.check(h, &mut c, 0)?);
    db.execute_batch(
        "INSERT INTO record VALUES(2,2,randomblob(16),18.0);
        UPDATE record SET delivered_date=19 WHERE rec_id=1;",
    )?;
    ensure!(!app.check(h, &mut c, 0)?);
    db.execute_batch(
        "DELETE FROM record WHERE rec_id=1;
        INSERT INTO record VALUES(1,1,randomblob(16),19.0);
        INSERT INTO record VALUES(3,1,randomblob(16),NULL);",
    )?;
    ensure!(app.check(h, &mut c, 0)? && !app.check(h, &mut c, 0)?);
    ensure!(c.position > state.position);
    db.execute_batch("UPDATE app SET identifier='other.app' WHERE app_id=1")?;
    ensure!(app.check(h, &mut c, 0).is_err());
    ensure!(alert("telegram-lite")?.check(h, &mut c, 0).is_err());
    db.execute_batch("INSERT INTO app VALUES(8,'org.Telegram.desktop')")?;
    ensure!(alert("telegram-lite")?.snapshot(h).is_err());
    Ok(())
}

#[test]
fn safari_web_app_is_bound_without_storing_a_url_or_path() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let h = temp.path();
    let db = index(h)?;
    for (i, host) in ["www.instagram.com", "www.instagram.com.example.org"]
        .iter()
        .enumerate()
    {
        let app = h.join(format!("Web App {i}.app"));
        let file = app.join("Contents/Info.plist");
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(
            &file,
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
        <plist version="1.0"><dict>
        <key>CFBundleIdentifier</key><string>com.apple.Safari.WebApp.example-{i}</string>
        <key>WKManifestURL</key><string>https://{host}/demo?test-marker</string>
        </dict></plist>"#
            ),
        )?;
        let a = alert(app.to_str().unwrap())?;
        ensure!(a.instagram == (i == 0));
        let serialized = serde_json::to_string(&a)?;
        ensure!(!serialized.contains("Web App") && !serialized.contains("test-marker"));
        let mut cursor = a.snapshot(h)?;
        ensure!(!a.check(h, &mut cursor, 0)?);
        db.execute("INSERT INTO app(identifier) VALUES(?1)", [&a.app])?;
        db.execute_batch("INSERT INTO record(app_id,uuid,delivered_date) VALUES(last_insert_rowid(),randomblob(16),40.0)")?;
        ensure!(a.check(h, &mut cursor, 0)?);
        fs::rename(&file, app.join("old"))?;
        symlink(app.join("old"), file)?;
        ensure!(alert(app.to_str().unwrap()).is_err());
    }
    for bad in [
        "telegram*",
        "com.%",
        "..",
        "com.test/x",
        "bad\\0",
        "example.☠",
    ] {
        ensure!(alert(bad).is_err());
    }
    Ok(())
}

#[test]
fn notification_burst_is_one_wake_and_stop_is_final() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let db = index(h)?;
    let (_svc, _anchor) = first(h, &["watch", "--target", "wait", "signal", "hold"])?;
    let state = run(h, &["alert-check", "--app", "telegram-lite"])?;
    ensure!(state["registered"] == true && state["recent_deliveries"] == 0);
    let a = run(
        h,
        &[
            "watch",
            "--target",
            "wait",
            "app-alert",
            "--app",
            "telegram-lite",
        ],
    )?;
    let id = a["id"].as_str().unwrap();
    let same = run(
        h,
        &[
            "watch",
            "--target",
            "wait",
            "app-alert",
            "--app",
            "org.telegram.desktop",
        ],
    )?;
    ensure!(same["id"] == id);
    db.execute_batch("INSERT INTO record(app_id,uuid,delivered_date)
        VALUES(3,randomblob(16),unixepoch()-978307200),(2,randomblob(16),unixepoch()-978307200),(2,randomblob(16),unixepoch()-978307200);")?;
    ensure!(run(h, &["await", id, "--generation", "1", "--timeout", "6"])?["state"] == "matched");
    let matched = run(h, &["show", id])?;
    ensure!(matched["cursor"]["matches"].as_array().unwrap().len() == 2);
    run(h, &["rearm", id, "--generation", "1"])?;
    ensure!(run(h, &["show", id])?["phase"] == "armed");
    ensure!(run(h, &["stop", id, "--generation", "2"])?["state"] == "stopped");
    ensure!(!command(h, &["show", id]).output()?.status.success());
    Ok(())
}
