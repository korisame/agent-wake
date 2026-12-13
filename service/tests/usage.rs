//! Synthetic rollouts only. No account, tokens, text or network required.
use agent_wake::{
    events::Events,
    sources::{Cursor, Source},
};
use anyhow::{Result, ensure};
use rusqlite::Connection;
use serde_json::json;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

fn fixture(h: &Path, initial: &[u8]) -> Result<(Source, PathBuf, Cursor)> {
    let id = uuid::Uuid::new_v4().to_string();
    let dir = h.join(".codex/sessions/2000/01/01");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("rollout-2000-01-01T00-00-00-{id}.jsonl"));
    fs::write(&path, initial)?;
    let db = Connection::open(h.join(".codex/state_5.sqlite"))?;
    db.execute_batch("CREATE TABLE threads(id TEXT,rollout_path TEXT,archived INTEGER)")?;
    db.execute(
        "INSERT INTO threads VALUES(?1,?2,0)",
        [id.as_str(), path.to_str().unwrap()],
    )?;
    let mut src = Source::CodexUsage {
        thread: id,
        percent: 99,
    };
    src.normalize()?;
    let cur = src.snapshot(h, None)?;
    Ok((src, path, cur))
}
fn record(first: f64, second: Option<f64>) -> String {
    format!(
        "{}\n",
        json!({"type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"window_minutes":300,"used_percent":first},"secondary":second.map(|v|json!({"window_minutes":10080,"used_percent":v}))}}})
    )
}
#[test]
fn usage_only_fresh_valid_core_records_and_one_event_per_crossing() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let (src, p, mut c) = fixture(h, record(100., None).as_bytes())?;
    let mut ev = Events::new()?;
    src.subscribe(h, &c, &mut ev)?;
    let mut f = fs::OpenOptions::new().append(true).open(&p)?;
    let hit = record(90., Some(99.));
    for skip in [
        record(98.9, None),
        record(100., None).replace("codex", "other"),
        record(99., None).replace("event_msg", "response_item"),
        record(99., None).replace("token_count", "user_message"),
        record(101., None),
        record(99., None).replace("300", "10"),
        "malformed\n".into(),
        "{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"rate_limits\":null}}\n"
            .into(),
        format!("{}\n", "x".repeat(200_000)),
    ] {
        f.write_all(skip.as_bytes())?
    }
    f.write_all(&hit.as_bytes()[..26])?;
    ensure!(ev.wait(Duration::from_secs(2))?);
    assert!(!src.check(h, &mut c, 0, false)?);
    let at = c.position;
    assert!(!src.check(h, &mut c, 0, false)?);
    assert_eq!(c.position, at);
    f.write_all(&hit.as_bytes()[26..])?;
    f.write_all(hit.as_bytes())?;
    assert!(src.check(h, &mut c, 0, false)?);
    assert_eq!(c.matches, [10080]);
    assert!(!src.check(h, &mut c, 0, false)?);
    f.write_all(record(30., Some(20.)).as_bytes())?;
    f.write_all(record(100., Some(5.)).as_bytes())?;
    assert!(src.check(h, &mut c, 0, false)?);
    assert_eq!(c.matches, [300]);
    assert!(!serde_json::to_string(&c)?.contains("token_count"));
    Ok(())
}
#[test]
fn usage_partial_at_arm_truncation_and_replacement() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let hit = record(99., None);
    let (src, p, mut c) = fixture(h, &hit.as_bytes()[..40])?;
    let mut f = fs::OpenOptions::new().append(true).open(&p)?;
    f.write_all(&hit.as_bytes()[40..])?;
    assert!(src.check(h, &mut c, 0, false)?);
    f.set_len(0)?;
    assert!(src.check(h, &mut c, 0, false).is_err());
    fs::rename(&p, p.with_extension("old"))?;
    fs::write(&p, hit)?;
    assert!(src.check(h, &mut c, 0, false).is_err());
    let mut wrong = c.clone();
    wrong.binding = "../../other".to_string();
    assert!(src.check(h, &mut wrong, 0, false).is_err());
    let mut invalid = Source::CodexUsage {
        thread: uuid::Uuid::new_v4().to_string(),
        percent: 0,
    };
    assert!(invalid.normalize().is_err());
    Ok(())
}
#[test]
fn usage_skip_incomplete_oversize_and_wait_for_newline() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let (src, p, mut c) = fixture(h, b"")?;
    let mut f = fs::OpenOptions::new().append(true).open(p)?;
    f.write_all(&vec![b'x'; 200_000])?;
    assert!(!src.check(h, &mut c, 0, false)?);
    assert_eq!(c.position, 0);
    f.write_all(b"\n")?;
    assert!(!src.check(h, &mut c, 0, false)?);
    assert_eq!(c.position, 200_001);
    f.write_all(record(100., None).as_bytes())?;
    assert!(src.check(h, &mut c, 0, false)?);
    Ok(())
}

#[test]
fn missing_window_cannot_clear_a_previous_high_reading() -> Result<()> {
    let d = tempfile::tempdir()?;
    let (src, p, mut c) = fixture(d.path(), b"")?;
    let mut f = fs::OpenOptions::new().append(true).open(p)?;
    f.write_all(record(30., Some(99.)).as_bytes())?;
    assert!(src.check(d.path(), &mut c, 0, false)?);
    f.write_all(record(30., None).as_bytes())?;
    f.write_all(record(30., Some(100.)).as_bytes())?;
    assert!(!src.check(d.path(), &mut c, 0, false)?);
    f.write_all(record(5., Some(1.)).as_bytes())?;
    f.write_all(record(99., Some(2.)).as_bytes())?;
    assert!(src.check(d.path(), &mut c, 0, false)?);
    assert_eq!(c.matches, [300]);
    Ok(())
}

#[test]
fn streamed_metadata_after_large_ignored_field_survives_partial_writes() -> Result<()> {
    let d = tempfile::tempdir()?;
    let (src, p, mut c) = fixture(d.path(), b"")?;
    let mut f = fs::OpenOptions::new().append(true).open(p)?;
    let v = record(99., None).replacen(
        '{',
        &format!(r#"{{"ignored":"{}", "#, "ignore".repeat(50_000)),
        1,
    );
    f.write_all(v.trim_end().as_bytes())?;
    assert!(!src.check(d.path(), &mut c, 0, false)?);
    assert_eq!(c.position, 0);
    f.write_all(b"\n")?;
    assert!(src.check(d.path(), &mut c, 0, false)?);
    assert_eq!(c.matches, [300]);
    assert!(!serde_json::to_string(&c)?.contains("ignore"));
    Ok(())
}
