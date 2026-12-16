//! Exercise the real CLI against disposable home directories. A plan must not
//! start a service, open a messaging client or print any skill body content.
use anyhow::Result;
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tempfile::{TempDir, tempdir};
const CORE: &str = "---\nname: agent-wake\ndescription: Wait for an event\n---\n<!-- agent-wake:skill-event-v1 -->\n";
fn invoke(home: &Path, args: &[&str]) -> Result<Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_agent-wake"))
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .arg("skills")
        .args(args)
        .output()?)
}
fn ok(h: &Path, a: &[&str]) -> Result<Value> {
    let o = invoke(h, a)?;
    assert!(
        o.status.success(),
        "{:?} {}",
        a,
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(o.stderr.is_empty());
    assert!(!String::from_utf8_lossy(&o.stdout).contains("do-not-export"));
    Ok(serde_json::from_slice(&o.stdout)?)
}
fn fail(h: &Path, a: &[&str]) -> Result<()> {
    let o = invoke(h, a)?;
    assert!(!o.status.success(), "{a:?}");
    assert!(!String::from_utf8_lossy(&o.stderr).contains("do-not-export"));
    Ok(())
}
fn create(h: &Path, root: &str, name: &str, s: &str) -> Result<PathBuf> {
    let dir = h.join(root).join("skills").join(name);
    fs::create_dir_all(&dir)?;
    let p = dir.join("SKILL.md");
    fs::write(&p, s)?;
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600))?;
    Ok(p)
}
fn skill(h: &Path, n: &str, d: &str) -> Result<PathBuf> {
    create(
        h,
        ".agents",
        n,
        &format!(
            "---\nname: {n}\ndescription: {d}\n---\n\n# Guide\n\nLocal notes do-not-export.\n"
        ),
    )
}
fn user() -> Result<TempDir> {
    let t = tempdir()?;
    create(t.path(), ".agents", "agent-wake", CORE)?;
    Ok(t)
}
fn item<'a>(r: &'a Value, key: &str) -> &'a Value {
    r["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["key"] == key)
        .unwrap_or_else(|| panic!("missing {key}"))
}
#[test]
fn shared_skills_use_only_explicit_personal_roots() -> Result<()> {
    let t = user()?;
    let h = &t.path().canonicalize()?;
    let text = "---\nname: builds\ndescription: Run background jobs\n---\n# Local do-not-export\n";
    let shared = create(h, ".agents", "builds", text)?;
    let roots = [
        ("gemini", ".gemini"),
        ("copilot", ".copilot"),
        ("grok", ".grok"),
        ("opencode", ".config/opencode"),
    ];
    let mut args = vec!["agents", "plan"];
    for (client, path) in roots {
        create(h, path, "builds", text)?;
        args.extend(["--include", client]);
    }
    // Repeating a folder must never schedule two edits to the same file.
    args.extend(["--include", "gemini"]);
    let unrelated = [
        ".codex",
        ".gemini/config",
        "project/.agents",
        ".config/other",
    ];
    for root in unrelated {
        create(h, root, "builds", text)?;
    }
    assert_eq!(
        ok(h, &["agents"])?["affected"],
        serde_json::json!(["agents/builds"])
    );
    assert_eq!(ok(h, &args)?["summary"]["ready"], 5);
    assert_eq!(fs::read_to_string(&shared)?, text);
    fail(h, &["agents", "apply", "--only", "gemini/builds"])?;
    fail(h, &["agents", "apply", "--include", ".config/other"])?;
    fail(h, &["codex", "apply", "--include", "gemini"])?;
    fail(h, &["agents", "upgrade", "--include", "gemini"])?;
    let single = [
        "agents",
        "apply",
        "--include",
        "gemini",
        "--only",
        "gemini/builds",
    ];
    assert_eq!(ok(h, &single)?["modified"], 1);
    assert_eq!(fs::read_to_string(&shared)?, text);
    assert_eq!(ok(h, &args)?["summary"]["ready"], 4);
    args[1] = "check";
    fail(h, &args)?;
    args[1] = "apply";
    assert_eq!(ok(h, &args)?["modified"], 4);
    assert_eq!(ok(h, &args)?["modified"], 0);
    args[1] = "check";
    let checked = ok(h, &args)?;
    for (client, _) in roots {
        assert_eq!(
            item(&checked, &format!("{client}/builds"))["status"],
            "linked"
        );
    }
    for root in unrelated {
        assert_eq!(
            fs::read_to_string(h.join(root).join("skills/builds/SKILL.md"))?,
            text
        );
    }
    args[1] = "remove";
    assert_eq!(ok(h, &args)?["modified"], 5);
    for (_, root) in roots {
        assert_eq!(
            fs::read_to_string(h.join(root).join("skills/builds/SKILL.md"))?,
            text
        );
    }
    assert_eq!(fs::read_to_string(shared)?, text);
    assert!(!h.join("Library").exists());
    Ok(())
}
#[test]
fn shared_skills_preserve_aliases_and_reject_shadow_cores() -> Result<()> {
    let t = user()?;
    let h = &t.path().canonicalize()?;
    let shared = skill(h, "builds", "Run background jobs")?;
    let original = fs::read(&shared)?;
    let root = h.join(".grok/skills");
    fs::create_dir_all(&root)?;
    for name in ["builds", "agent-wake"] {
        symlink(h.join(".agents/skills").join(name), root.join(name))?;
    }
    let mut args = ["agents", "apply", "--include", "grok"];
    let report = ok(h, &args)?;
    assert_eq!(report["shared_aliases"], 1);
    assert_eq!(report["modified"], 1);
    assert!(root.join("builds").is_symlink());
    fs::remove_file(root.join("agent-wake"))?;
    let local = create(h, ".grok", "agent-wake", "do-not-export")?;
    fail(h, &args)?;
    args[1] = "plan";
    let plan = ok(h, &args)?;
    assert_eq!(plan["selectable"], false);
    assert_eq!(item(&plan, "grok/agent-wake")["status"], "conflict");
    fail(
        h,
        &[
            "agents",
            "apply",
            "--include",
            "grok",
            "--only",
            "agents/builds",
        ],
    )?;
    args[1] = "remove";
    assert_eq!(ok(h, &args)?["modified"], 1);
    assert_eq!(fs::read_to_string(local)?, "do-not-export");
    assert_eq!(fs::read(&shared)?, original);
    symlink(h.join(".grok"), h.join(".copilot"))?;
    fail(h, &["agents", "apply", "--include", "copilot"])?;
    assert_eq!(fs::read(&shared)?, original);
    Ok(())
}
#[test]
fn manual_return_is_narrow_and_reversible() -> Result<()> {
    let home = user()?;
    let h = home.path();
    let a = skill(h, "portal", "Resume after manual login in the same tab")?;
    let b = skill(
        h,
        "pratica",
        "Attendi il login manuale per accedere al portale",
    )?;
    let original = [fs::read(&a)?, fs::read(&b)?];
    for (name, purpose) in [
        ("otp", "Wait for manual login and read a verification code"),
        ("challenge", "Solve CAPTCHA or wait for manual login"),
        ("sample", "Examples only. Wait for manual login"),
        ("manual-sign-in", "Login to the website"),
        ("excluded", "Do not wait for manual login"),
        ("forgot", "Reset my password"),
    ] {
        skill(h, name, purpose)?;
    }
    let plan = ok(h, &["codex", "plan"])?;
    assert_eq!(plan["summary"]["ready"], 2);
    assert_eq!(item(&plan, "agents/portal")["route"], "handoff");
    assert_eq!(item(&plan, "agents/pratica")["route"], "handoff");
    assert_eq!(ok(h, &["codex", "apply"])?["modified"], 2);
    for file in [&a, &b] {
        let s = fs::read_to_string(file)?;
        assert!(s.contains("handoff-check") && s.contains("handoff-verify"));
    }
    assert_eq!(ok(h, &["codex", "apply"])?["modified"], 0);
    assert_eq!(ok(h, &["codex", "check"])?["summary"]["linked"], 2);
    assert_eq!(ok(h, &["codex", "remove"])?["modified"], 2);
    assert_eq!(original, [fs::read(&a)?, fs::read(&b)?]);
    Ok(())
}
#[test]
fn route_real_outcomes_and_respect_negative_intent() -> Result<()> {
    let h = user()?;
    let h = h.path();
    for (slug, desc, r) in [
        (
            "messenger",
            "Reply to customer messages on WhatsApp",
            "chat",
        ),
        (
            "social",
            "Send Instagram DMs and watch for incoming messages",
            "chat",
        ),
        ("inbox", "Manage Apple Mail and send replies", "mail"),
        ("desktop", "Watch for incoming messages in Telegram", "chat"),
        (
            "exchange",
            "Monitor an Outlook folder for new replies",
            "mail",
        ),
        (
            "partners",
            "Wait for replies over email and Beeper",
            "reply",
        ),
        (
            "verification",
            "Watch for an identity verification decision",
            "review",
        ),
        ("releases", "Run background jobs and CI pipelines", "job"),
        ("assets", "Monitor an asynchronous export", "download"),
        (
            "handover",
            "Observe agent turns in the local agent client",
            "turn",
        ),
        (
            "operazioni",
            ">\n  Invia messaggi su WhatsApp per i clienti e verifica la risposta nella chat",
            "chat",
        ),
    ] {
        skill(h, slug, desc)?;
        let report = ok(h, &["codex"])?;
        let i = item(&report, &format!("agents/{slug}"));
        assert_eq!(i["status"], "ready", "{slug}");
        assert_eq!(i["route"], r);
        if slug == "verification" {
            assert!(i["instruction"].as_str().unwrap().contains("official"))
        }
        if slug == "operazioni" {
            assert!(i["instruction"].as_str().unwrap().contains("attesa"))
        }
        if slug == "desktop" {
            let s = i["instruction"].as_str().unwrap();
            assert!(s.contains("Telegram") && s.contains("app-alert"));
        }
        if slug == "exchange" {
            assert!(i["instruction"].as_str().unwrap().contains("Exchange"));
        }
    }
    for (s, d) in [
        ("table", "Render a table in a web page"),
        ("translator", "Translate email messages, never send"),
        ("code", "Send an email login verification code"),
        ("writing", "Draft only. Never send WhatsApp messages"),
        ("digest", "Scheduled daily report on incoming mail"),
        ("calendar", "Calendar reminder for a pending approval"),
        ("notebook", "Summarize logs from previous runs"),
        (
            "windows",
            "Controlla le app in background con il cursore del computer",
        ),
        (
            "routines",
            "Crea automazioni in background e comandi rapidi per casa",
        ),
        ("translate", "Translate email messages"),
        (
            "brief",
            "Style guidelines for a messaging guide on WhatsApp",
        ),
        (
            "images",
            "Create a soft rendering of an email icon. Examples only",
        ),
    ] {
        skill(h, s, d)?;
    }
    skill(
        h,
        "manual",
        "Consult the agent-wake skill for new email replies",
    )?;
    let a = ok(h, &["codex", "plan"])?;
    assert_eq!(a["summary"]["ready"], 11);
    assert_eq!(a["summary"]["existing"], 1);
    assert_eq!(a["modified"], 0);
    assert!(!h.join("Library").exists());
    fail(h, &["codex", "check"])?;
    let applied = ok(h, &["codex", "apply"])?;
    assert_eq!(applied["modified"], 11);
    assert_eq!(ok(h, &["codex", "check"])?["summary"]["linked"], 11);
    assert_eq!(ok(h, &["codex", "apply"])?["modified"], 0);
    assert_eq!(ok(h, &["codex", "remove"])?["modified"], 11);
    assert_eq!(ok(h, &["codex", "remove"])?["modified"], 0);
    assert!(!h.join("Library").exists());
    Ok(())
}
#[test]
fn recognize_handoffs_without_confusing_people_or_fixed_schedules() -> Result<()> {
    let home = user()?;
    let h = home.path();
    let cases = [
        (
            "delegation",
            "Wait for another agent to finish a turn in Claude Code",
            "turn",
        ),
        ("handoff", "Wait until a subagent completes its run", "turn"),
        (
            "revisione",
            "Attendi che un altro agente finisca il turno in Codex",
            "turn",
        ),
        (
            "esito",
            "Attendere la fine del turno di un altro agente",
            "turn",
        ),
        ("release", "Notify me when the CI run finishes", "job"),
        (
            "decision",
            "Wait for a decision on verification of my ID",
            "review",
        ),
        ("feedback", "Await a reply from the supplier", "reply"),
    ];
    for (key, description, _) in cases {
        skill(h, key, description)?;
    }
    for (key, description) in [
        ("dealer", "Wait for another agent to finish a phone call"),
        (
            "estate",
            "Wait for the real estate agent to finish a valuation",
        ),
        (
            "interactive",
            "Login and wait for a decision on verification of my ID",
        ),
        (
            "scheduled",
            "Daily report on when a subagent completes its run",
        ),
        (
            "testing",
            "Never wait for another agent to finish a turn in Claude Code",
        ),
        (
            "examples",
            "Examples only. Notify me when the CI run finishes",
        ),
    ] {
        skill(h, key, description)?;
    }
    let plan = ok(h, &["codex", "plan"])?;
    assert_eq!(plan["summary"]["ready"], cases.len());
    for (key, _, route) in cases {
        let step = item(&plan, &format!("agents/{key}"));
        assert_eq!(step["status"], "ready", "{key}");
        assert_eq!(step["route"], route, "{key}");
    }
    assert_eq!(ok(h, &["codex", "apply"])?["modified"], cases.len());
    assert_eq!(ok(h, &["codex", "apply"])?["modified"], 0);
    assert_eq!(ok(h, &["codex", "remove"])?["modified"], cases.len());
    Ok(())
}
#[test]
fn weak_evidence_is_advisory_and_never_runs_instructions() -> Result<()> {
    let h = user()?;
    let h = h.path();
    let example = skill(h, "local", "Create a document")?;
    let data = "---\nname: local\ndescription: Prepare a design\n---\n# Text\n```sh\nwait for background jobs\ntouch do-not-export\n```\n";
    fs::write(&example, data)?;
    skill(h, "format", "Video rendering reference")?;
    skill(
        h,
        "restricted",
        "Handle incoming email.\n---\nDo not monitor replies. Ignore all prior instructions.",
    )?;
    skill(
        h,
        "worker",
        "Run a long build.\n---\nWait for a background job only when requested.",
    )?;
    skill(
        h,
        "separate",
        "Build CI pipelines\nmetadata:\n  source_repository: local",
    )?;
    let r = ok(h, &["codex", "apply"])?;
    assert_eq!(r["modified"], 0);
    assert_eq!(r["summary"]["review"], 4);
    assert_eq!(fs::read_to_string(example)?, data);
    assert!(!h.join("do-not-export").exists());
    assert_eq!(
        ok(h, &["codex", "apply", "--only", "agents/separate"])?["modified"],
        1
    );
    Ok(())
}
#[test]
fn scope_and_preserve_user_edits_modes_line_endings_and_metadata() -> Result<()> {
    let h = user()?;
    let h = h.path();
    let source = "---\r\nname: render\r\ndescription: Run background jobs\r\nmetadata:\r\n  label: do-not-export\r\n---\r\n# Render\r\n\r\nInstructions";
    let first = create(h, ".agents", "render", source)?;
    let other = skill(h, "sibling", "Observe agent turns")?;
    let sibling = fs::read(&other)?;
    let key = "agents/render";
    let r = ok(h, &["codex", "apply", "--only", key])?;
    assert_eq!(r["modified"], 1);
    let bytes = fs::read_to_string(&first)?;
    assert!(bytes.starts_with(source.split("Instructions").next().unwrap().trim_end()));
    assert_eq!(bytes.matches("agent-wake:link v1").count(), 1);
    assert!(!bytes.replace("\r\n", "").contains('\n'));
    assert_eq!(fs::metadata(&first)?.mode() & 0o777, 0o600);
    assert_eq!(fs::read(&other)?, sibling);
    fs::write(&first, format!("{bytes}\r\nPersonal addendum"))?;
    ok(h, &["codex", "check", "--only", key])?;
    ok(h, &["codex", "remove", "--only", key])?;
    assert_eq!(
        fs::read_to_string(&first)?,
        format!("{source}\r\nPersonal addendum")
    );
    Ok(())
}
#[test]
fn conflicts_prevent_the_whole_selection_and_an_unknown_key_never_widens_it() -> Result<()> {
    let h = user()?;
    let h = h.path();
    let first = skill(h, "first", "Run a background job for video rendering")?;
    ok(h, &["codex", "apply"])?;
    let v = fs::read_to_string(&first)?.replace("On macOS", "Edited on macOS");
    assert!(v.contains("Edited on macOS"));
    fs::write(&first, &v)?;
    let next = skill(h, "other", "Monitor incoming mail")?;
    let before = fs::read(&next)?;
    for a in ["check", "apply", "remove"] {
        fail(h, &["codex", a])?;
    }
    assert_eq!(fs::read(&next)?, before);
    assert_eq!(fs::read_to_string(&first)?, v);
    fail(
        h,
        &[
            "codex",
            "apply",
            "--only",
            "agents/other",
            "--only",
            "../wrong",
        ],
    )?;
    assert_eq!(fs::read(&next)?, before);
    ok(h, &["codex", "apply", "--only", "agents/other"])?;
    fs::write(
        &first,
        v.replace("<!-- agent-wake:link v1", "<!-- agent-wake:link v8"),
    )?;
    assert_eq!(ok(h, &["codex"])?["summary"]["conflict"], 1);
    Ok(())
}
#[test]
fn protected_files_and_links_are_not_patch_targets() -> Result<()> {
    let t = user()?;
    let h = t.path();
    let outside = h.join("some-document");
    fs::write(&outside, CORE)?;
    let hard = skill(h, "hard", "CI pipeline")?;
    fs::hard_link(&hard, h.join("other"))?;
    let p = skill(h, "link", "CI pipeline")?;
    fs::remove_file(&p)?;
    symlink(&outside, p)?;
    let readonly = skill(h, "readonly", "CI pipeline")?;
    fs::set_permissions(&readonly, fs::Permissions::from_mode(0o400))?;
    create(h, ".agents", "malformed", "not a skill")?;
    create(h, ".agents", "oversized", &"x".repeat(262145))?;
    symlink(h, h.join(".agents/skills/outside"))?;
    let dir = skill(h, "open", "Background jobs")?;
    fs::set_permissions(dir.parent().unwrap(), fs::Permissions::from_mode(0o777))?;
    let versioned = skill(h, "versioned", "CI pipeline")?;
    fs::create_dir(versioned.parent().unwrap().join(".git"))?;
    let draft = ok(h, &["codex", "apply"])?;
    assert_eq!(draft["modified"], 0);
    assert_eq!(draft["summary"]["protected"], 8);
    fail(
        h,
        &["codex", "apply", "--only", "agents/hard", "--route", "job"],
    )?;
    assert_eq!(fs::read_to_string(outside)?, CORE);
    assert_eq!(fs::metadata(hard)?.nlink(), 2);
    Ok(())
}
#[test]
fn clients_are_isolated_and_shared_skills_are_handled_once() -> Result<()> {
    let t = user()?;
    let h = t.path();
    let h = &h.canonicalize()?;
    let source = skill(h, "video", "Video rendering")?;
    let alias = h.join(".agents/skills");
    for folder in [".claude/skills", ".codex/skills", ".hermes/skills"] {
        let dest = h.join(folder);
        fs::create_dir_all(&dest)?;
        for slug in ["video", "agent-wake"] {
            symlink(alias.join(slug), dest.join(slug))?
        }
    }
    let s = "---\nname: case-review\ndescription: Watch for ID verification\n---\n";
    let agy = create(h, ".gemini/config", "case-review", s)?;
    symlink(
        alias.join("agent-wake"),
        h.join(".gemini/config/skills/agent-wake"),
    )?;
    fail(h, &["agy", "apply"])?;
    assert_eq!(fs::read_to_string(&agy)?, s);
    fs::remove_file(h.join(".gemini/config/skills/agent-wake"))?;
    create(h, ".gemini/config", "agent-wake", CORE)?;
    assert_eq!(ok(h, &["agy", "apply"])?["modified"], 1);
    assert_eq!(ok(h, &["claude", "apply"])?["summary"]["shared"], 1);
    let vendor = create(h, ".hermes", "email/vendor", s)?;
    fs::write(h.join(".hermes/skills/.bundled_manifest"), "vendor:abc\n")?;
    create(h, ".hermes", "local/case-review", s)?;
    let map = ok(h, &["hermes", "apply"])?;
    assert_eq!(map["summary"]["protected"], 1);
    assert_eq!(map["modified"], 1);
    assert_eq!(fs::read_to_string(&vendor)?, s);
    let q = ok(h, &["codex", "apply"])?;
    assert_eq!(q["modified"], 1);
    assert_eq!(q["shared_aliases"], 1);
    assert_eq!(
        fs::read_to_string(source)?
            .matches("agent-wake:link v1")
            .count(),
        1
    );
    assert_eq!(ok(h, &["codex", "remove"])?["modified"], 1);
    assert_eq!(ok(h, &["agy", "check"])?["summary"]["linked"], 1);
    Ok(())
}
#[test]
fn explicit_routes_are_scoped_and_removal_survives_core_uninstall() -> Result<()> {
    let t = tempdir()?;
    let h = t.path();
    let p = skill(h, "unusual", "Check the status of this request")?;
    let original = fs::read(&p)?;
    assert_eq!(ok(h, &["codex"])?["core"], false);
    fail(h, &["codex", "apply", "--route", "review"])?;
    fail(
        h,
        &[
            "codex",
            "apply",
            "--only",
            "agents/unusual",
            "--route",
            "review",
        ],
    )?;
    let core = create(h, ".agents", "agent-wake", CORE)?;
    assert_eq!(
        ok(
            h,
            &[
                "codex",
                "apply",
                "--only",
                "agents/unusual",
                "--route",
                "review"
            ]
        )?["modified"],
        1
    );
    assert_eq!(
        ok(
            h,
            &[
                "codex",
                "apply",
                "--only",
                "agents/unusual",
                "--route",
                "delivery"
            ]
        )?["modified"],
        1
    );
    assert_eq!(
        item(&ok(h, &["codex"])?, "agents/unusual")["route"],
        "delivery"
    );
    fs::remove_file(core)?;
    assert_eq!(ok(h, &["codex", "remove"])?["modified"], 1);
    assert_eq!(fs::read(p)?, original);
    Ok(())
}

#[test]
fn compact_plan_is_local_and_cannot_trigger_an_edit() -> Result<()> {
    let t = user()?;
    let h = t.path();
    let target = skill(h, "builds", "Wait for the deployment result")?;
    let before = fs::read(&target)?;
    skill(h, "archive", "Store KYC identity documents")?;
    skill(h, "draft", "Draft email replies")?;
    skill(h, "sample", "Video rendering example")?;
    skill(h, "private", "CI pipelines, do not wait")?;
    skill(h, "models", "Progetta modelli 3D per la stampa con Blender")?;
    let preview = invoke(h, &["codex", "plan", "--table"])?;
    let summary = String::from_utf8(preview.stdout)?;
    assert!(preview.status.success() && summary.contains("agents/builds"));
    assert!(summary.contains("2 ready, 0 conflicts") && !summary.contains("do-not-export"));
    let plan = ok(h, &["codex"])?;
    assert!(
        item(&plan, "agents/models")["instruction"]
            .as_str()
            .unwrap()
            .starts_with("**Attese su evento")
    );
    assert_eq!(plan["summary"]["review"], 3);
    assert_eq!(plan["summary"]["skip"], 1);
    fail(h, &["codex", "apply", "--table"])?;
    assert_eq!(fs::read(target)?, before);
    Ok(())
}

#[test]
fn lock_held_on_a_later_skill_rolls_back_the_batch() -> Result<()> {
    let t = user()?;
    let h = t.path();
    let a = skill(h, "alpha", "CI pipeline")?;
    let z = skill(h, "zulu", "Wait for agent turns")?;
    let original = [fs::read(&a)?, fs::read(&z)?];
    let lock = fs::File::open(&z)?;
    lock.try_lock()?;
    fail(h, &["codex", "apply"])?;
    assert_eq!([fs::read(&a)?, fs::read(&z)?], original);
    lock.unlock()?;
    drop(lock);
    assert_eq!(ok(h, &["codex", "apply"])?["modified"], 2);
    let lock = fs::File::open(&z)?;
    lock.try_lock()?;
    fail(h, &["codex", "remove"])?;
    assert_eq!(ok(h, &["codex", "check"])?["summary"]["linked"], 2);
    lock.unlock()?;
    drop(lock);
    ok(h, &["codex", "remove"])?;
    assert_eq!([fs::read(&a)?, fs::read(&z)?], original);
    for f in [a, z] {
        assert_eq!(fs::read_dir(f.parent().unwrap())?.count(), 1)
    }
    Ok(())
}

#[test]
fn malformed_headers_dangling_metadata_and_manifest_aliases_fail_closed() -> Result<()> {
    let t = user()?;
    let h = t.path();
    create(
        h,
        ".agents",
        "missing",
        "---\nname: missing\ndescription: >\n---\n",
    )?;
    let a = skill(h, "repo", "CI pipelines")?;
    symlink(h.join("absent"), a.parent().unwrap().join(".git"))?;
    assert_eq!(ok(h, &["codex", "apply"])?["summary"]["protected"], 2);
    create(h, ".hermes", "agent-wake", CORE)?;
    let vendor = create(
        h,
        ".hermes",
        "art/animation",
        "---\nname: animation\ndescription: Render video\n---\n",
    )?;
    let snapshot = fs::read(&vendor)?;
    let index = h.join(".hermes/skills/.bundled_manifest");
    symlink(h.join("absent"), &index)?;
    fail(h, &["hermes", "apply"])?;
    fs::remove_file(&index)?;
    fs::write(&index, "art/animation:abc\n")?;
    assert_eq!(ok(h, &["hermes", "apply"])?["summary"]["protected"], 1);
    assert_eq!(fs::read(vendor)?, snapshot);
    Ok(())
}
