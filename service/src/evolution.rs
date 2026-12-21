//! Local evolution preference and deduplicated technical gap registry.
//! Stores only a mode (`ask` | `auto` | `off`) and short ASCII slug keys
//! (never URLs, emails, paths, tokens, or message text).
use super::*;
use std::io::Write;

const PREF_FILE: &str = "evolution.json";
const GAPS_FILE: &str = "gaps-seen.json";
const MAX_GAPS: usize = 200;

const BOUNDARIES: [&str; 5] = [
    "local_reversible_only_in_auto",
    "no_public_push",
    "no_tcc_or_permission_changes",
    "no_credential_or_auth_changes",
    "no_daemon_security_changes",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(super) enum Mode {
    /// Prompt once per distinct gap key before proposing a fix (safe default).
    #[default]
    Ask,
    /// Apply safe, local, reversible improvements without asking; never public pushes/TCC/auth.
    Auto,
    /// Do not propose or apply improvements automatically.
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(super) enum GapStatus {
    #[default]
    Seen,
    Handled,
    Dismissed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GapEntry {
    key: String,
    status: GapStatus,
    at: i64,
}

#[derive(Subcommand)]
pub(super) enum Command {
    /// Show the current evolution mode and gap count.
    Get,
    /// Set the local evolution mode (`ask`, `auto`, or `off`).
    Set {
        #[arg(value_enum)]
        mode: Mode,
    },
    /// Check (or atomically record with --record) a short technical gap slug.
    Gap {
        key: String,
        #[arg(long)]
        record: bool,
        #[arg(long, value_enum, default_value_t = GapStatus::Seen)]
        status: GapStatus,
    },
    /// List recorded technical gap slugs without altering preferences.
    List,
    /// Clear recorded gap slugs while keeping the current mode.
    Clear,
}

fn validate_key(key: &str) -> Result<()> {
    let bytes = key.as_bytes();
    ensure!(
        (2..=64).contains(&bytes.len())
            && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()),
        "gap key must be a 2-64 char lowercase slug ([a-z0-9][a-z0-9-]*)"
    );
    ensure!(
        bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-'),
        "gap key may contain only lowercase ASCII letters, digits, and hyphens"
    );
    ensure!(
        bytes.iter().any(u8::is_ascii_lowercase),
        "gap key must contain at least one letter"
    );
    Ok(())
}

fn read_mode(store: &Store) -> Result<(Mode, bool)> {
    let path = store.root.join(PREF_FILE);
    match path.symlink_metadata() {
        Ok(_) => Ok((Store::read_json(&path)?, true)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Mode::Ask, false)),
        Err(e) => Err(e.into()),
    }
}

fn read_gaps(store: &Store) -> Result<Vec<GapEntry>> {
    let path = store.root.join(GAPS_FILE);
    match path.symlink_metadata() {
        Ok(_) => Store::read_json(&path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

fn write_atomic<T: Serialize>(store: &Store, name: &str, value: &T) -> Result<()> {
    let path = store.root.join(name);
    let mut tmp = tempfile::NamedTempFile::new_in(&store.root)?;
    serde_json::to_writer(&mut tmp, value)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.persist(&path)?;
    File::open(&store.root)?.sync_all()?;
    Ok(())
}

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Ask => "ask",
        Mode::Auto => "auto",
        Mode::Off => "off",
    }
}

fn should_auto(mode: Mode, status: Option<GapStatus>) -> bool {
    mode == Mode::Auto && !matches!(status, Some(GapStatus::Handled | GapStatus::Dismissed))
}

pub(super) fn run(store: &Store, cmd: Option<Command>) -> Result<()> {
    let _guard = store.lock("state.lock")?;
    let payload = match cmd.unwrap_or(Command::Get) {
        Command::Get => {
            let (mode, configured) = read_mode(store)?;
            let gaps = read_gaps(store)?;
            serde_json::json!({
                "mode": mode_name(mode),
                "configured": configured,
                "gaps_count": gaps.len(),
                "boundaries": BOUNDARIES,
            })
        }
        Command::Set { mode } => {
            write_atomic(store, PREF_FILE, &mode)?;
            let (saved, _) = read_mode(store)?;
            serde_json::json!({
                "mode": mode_name(saved),
                "configured": true,
                "boundaries": BOUNDARIES,
            })
        }
        Command::Gap {
            key,
            record,
            status,
        } => {
            validate_key(&key)?;
            let (mode, _) = read_mode(store)?;
            let mut gaps = read_gaps(store)?;
            let existing = gaps.iter().position(|g| g.key == key);
            let prev_status = existing.map(|i| gaps[i].status);
            if record {
                let entry = GapEntry {
                    key: key.clone(),
                    status,
                    at: now_epoch(),
                };
                if let Some(i) = existing {
                    gaps[i] = entry;
                } else {
                    gaps.push(entry);
                    if gaps.len() > MAX_GAPS {
                        let drop_n = gaps.len() - MAX_GAPS;
                        gaps.drain(..drop_n);
                    }
                }
                write_atomic(store, GAPS_FILE, &gaps)?;
            }
            let effective_status = if record { Some(status) } else { prev_status };
            let previously_seen = prev_status.is_some();
            let should_prompt = mode == Mode::Ask && !previously_seen;
            let should_auto_apply = should_auto(mode, effective_status);
            serde_json::json!({
                "mode": mode_name(mode),
                "key": key,
                "recorded": record,
                "previously_seen": previously_seen,
                "seen": record || previously_seen,
                "status": effective_status,
                "should_prompt": should_prompt,
                "should_auto_apply_local": should_auto_apply,
                "boundaries": BOUNDARIES,
            })
        }
        Command::List => {
            let (mode, configured) = read_mode(store)?;
            let gaps = read_gaps(store)?;
            serde_json::json!({
                "mode": mode_name(mode),
                "configured": configured,
                "gaps": gaps,
                "boundaries": BOUNDARIES,
            })
        }
        Command::Clear => {
            let path = store.root.join(GAPS_FILE);
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            let (mode, configured) = read_mode(store)?;
            serde_json::json!({
                "mode": mode_name(mode),
                "configured": configured,
                "cleared": true,
                "gaps_count": 0,
            })
        }
    };
    output!("{}", serde_json::to_string(&payload)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf()).unwrap();
        (dir, store)
    }

    #[test]
    fn default_mode_is_ask_and_persists_set() -> Result<()> {
        let (_tmp, store) = temp_store();
        let (m, cfg) = read_mode(&store)?;
        assert_eq!(m, Mode::Ask);
        assert!(!cfg);
        write_atomic(&store, PREF_FILE, &Mode::Auto)?;
        let (m2, cfg2) = read_mode(&store)?;
        assert_eq!(m2, Mode::Auto);
        assert!(cfg2);
        Ok(())
    }

    #[test]
    fn key_validation_rejects_private_or_malformed_strings() {
        assert!(validate_key("ios-native-pin-handoff").is_ok());
        assert!(validate_key("site2-auth-gate").is_ok());
        for bad in [
            "",
            "a",
            "12345",
            "Upper-Case",
            "has space",
            "a@example.org",
            "https://example.org",
            "path/to/file",
            "with_underscore",
        ] {
            assert!(validate_key(bad).is_err(), "expected error for {bad}");
        }
    }

    #[test]
    fn gap_deduplicates_ask_and_respects_auto_and_clear() -> Result<()> {
        let (_tmp, store) = temp_store();
        // Ask mode: first claim prompts, second does not.
        run(
            &store,
            Some(Command::Gap {
                key: "ios-pin-handoff".into(),
                record: true,
                status: GapStatus::Seen,
            }),
        )?;
        let gaps = read_gaps(&store)?;
        assert_eq!(gaps.len(), 1);
        assert_eq!(gaps[0].status, GapStatus::Seen);
        assert!(!should_auto(Mode::Ask, Some(GapStatus::Seen)));
        assert!(should_auto(Mode::Auto, Some(GapStatus::Seen)));
        assert!(!should_auto(Mode::Auto, Some(GapStatus::Handled)));
        assert!(!should_auto(Mode::Auto, Some(GapStatus::Dismissed)));
        assert!(!should_auto(Mode::Off, None));
        run(&store, Some(Command::Set { mode: Mode::Auto }))?;
        run(&store, Some(Command::Clear))?;
        assert!(read_gaps(&store)?.is_empty());
        assert_eq!(read_mode(&store)?.0, Mode::Auto);
        Ok(())
    }

    #[test]
    fn caps_gap_registry_at_max() -> Result<()> {
        let (_tmp, store) = temp_store();
        for i in 0..(MAX_GAPS + 15) {
            run(
                &store,
                Some(Command::Gap {
                    key: format!("gap-{i}-check"),
                    record: true,
                    status: GapStatus::Seen,
                }),
            )?;
        }
        assert_eq!(read_gaps(&store)?.len(), MAX_GAPS);
        Ok(())
    }
}
