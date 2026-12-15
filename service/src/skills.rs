//! Optional discovery and reversible, scoped skill integration. No service state.
use crate::{
    skill_file as file,
    skill_routes::{self as route, Route},
};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, ValueEnum};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, ValueEnum, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Client {
    /// Shared personal skills only. Use --include to opt into a native folder.
    Agents,
    Codex,
    Agy,
    Claude,
    Hermes,
}
impl Client {
    fn roots(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Agents => &[("agents", ".agents/skills")],
            Self::Codex => &[("agents", ".agents/skills"), ("codex", ".codex/skills")],
            Self::Agy => &[
                ("config", ".gemini/config/skills"),
                ("cli", ".gemini/antigravity-cli/skills"),
                ("legacy", ".gemini/skills"),
                ("app", ".gemini/antigravity/skills"),
            ],
            Self::Claude => &[("claude", ".claude/skills")],
            Self::Hermes => &[("hermes", ".hermes/skills")],
        }
    }
}
// Standard user locations only. Never resolve a caller-provided path, a
// project configuration or a plugin manifest to choose a writable directory.
#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq, PartialOrd, Ord)]
enum Personal {
    Gemini,
    Copilot,
    Grok,
    Opencode,
}
impl Personal {
    fn root(self) -> (&'static str, &'static str) {
        match self {
            Self::Gemini => ("gemini", ".gemini/skills"),
            Self::Copilot => ("copilot", ".copilot/skills"),
            Self::Grok => ("grok", ".grok/skills"),
            Self::Opencode => ("opencode", ".config/opencode/skills"),
        }
    }
}
#[derive(Debug, Clone, Copy, ValueEnum, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Operation {
    /// Explain decisions locally. Do not write any files.
    Plan,
    /// Link high-confidence skills or just the reviewed selection.
    Apply,
    /// Fail on conflicts, missing integration or an unlinked recommendation.
    Check,
    /// Remove only intact blocks written by this version.
    Remove,
    /// Upgrade a pristine core skill. Run via packaging/skill.sh from the reviewed source.
    Upgrade,
}

#[derive(Debug, Args)]
pub struct Options {
    /// Scan just this client's standard personal skill folders.
    #[arg(value_enum)]
    client: Client,
    #[arg(value_enum, default_value = "plan")]
    action: Operation,
    /// With agents, also scan this client's standard personal skills. Repeat to combine.
    #[arg(long, value_enum, value_name = "CLIENT")]
    include: Vec<Personal>,
    /// Restrict to an exact key from the local plan. Repeat for several keys.
    #[arg(long, value_name = "KEY")]
    only: Vec<String>,
    /// Override the suggested event for a reviewed selection, never a link or bundle.
    #[arg(long, value_enum, requires = "only")]
    route: Option<Route>,
    /// Display the read-only plan as a compact local table instead of JSON.
    #[arg(long)]
    table: bool,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Ready,
    Review,
    Linked,
    Existing,
    Shared,
    Protected,
    Skip,
    Conflict,
}
#[derive(Serialize)]
struct Item {
    key: String,
    status: Status,
    route: Option<Route>,
    reason: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    instruction: Option<String>,
    #[serde(skip)]
    edit: Option<Change>,
}
struct Change {
    folder: PathBuf,
    before: String,
    after: String,
}
impl Item {
    fn report(key: &str, status: Status, reason: &'static str) -> Self {
        Self {
            key: key.into(),
            status,
            route: None,
            reason,
            instruction: None,
            edit: None,
        }
    }
}
const START: &str = "<!-- agent-wake:link";
const END: &str = "<!-- /agent-wake:link -->";
const CORE: &str = "<!-- agent-wake:skill-event-v1 -->";
const MAX: usize = 2048;
fn valid_name(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 128
        && v.as_bytes()[0].is_ascii_alphanumeric()
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
fn checked_dir(home: &Path, path: &Path) -> Result<bool> {
    let mut p = home.to_owned();
    for part in path.strip_prefix(home)?.components() {
        ensure!(
            matches!(part, std::path::Component::Normal(_)),
            "invalid skill folder"
        );
        p.push(part);
        match p.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            r => {
                r?;
                file::directory(&p)?;
            }
        }
    }
    Ok(true)
}
// The only recognized alias is a same-named personal skill under .agents.
// Never open a file through the symlink. Do not follow arbitrary link chains.
fn alias(home: &Path, dir: &Path, name: &str) -> bool {
    let target = home.join(".agents/skills").join(name);
    dir != target
        && fs::read_link(dir).is_ok_and(|p| p == target)
        && checked_dir(home, &target).unwrap_or(false)
        && file::text(&target.join("SKILL.md")).is_ok()
}
fn core_ready(home: &Path, client: Client) -> bool {
    client.roots().iter().any(|(_, rel)| {
        let parent = home.join(rel);
        if !checked_dir(home, &parent).unwrap_or(false) {
            return false;
        }
        let mut p = parent.join("agent-wake");
        if client != Client::Agy && alias(home, &p, "agent-wake") {
            p = home.join(".agents/skills/agent-wake")
        }
        checked_dir(home, &p).unwrap_or(false)
            && file::text(&p.join("SKILL.md")).is_ok_and(|s| {
                s.len() <= 65536
                    && parts(&s).is_some_and(|(head, body)| {
                        head.lines().any(|l| l == "name: agent-wake")
                            && body.lines().any(|l| l == CORE)
                    })
            })
    })
}
fn block(r: Route, it: bool, eol: &str) -> String {
    wrap(r, it, eol, &r.advice(it))
}
fn wrap(r: Route, it: bool, eol: &str, body: &str) -> String {
    let language = if it { "it" } else { "en" };
    format!(
        "{START} v1 {} {language} -->{eol}{body}{eol}{END}{eol}{eol}",
        r.tag(),
    )
}
struct Installed {
    route: Route,
    it: bool,
    original: String,
    outdated: bool,
}
fn parse_block(s: &str) -> Result<Option<Installed>> {
    if !s.contains("agent-wake:link") {
        return Ok(None);
    }
    ensure!(
        s.matches("agent-wake:link").count() == 2,
        "multiple or broken markers"
    );
    let i = s.find(START).context("missing start")?;
    ensure!(i == 0 || s[..i].ends_with('\n'), "broken line");
    let first = s[i..].lines().next().context("missing marker")?;
    let rest = first
        .strip_prefix("<!-- agent-wake:link v1 ")
        .and_then(|v| v.strip_suffix(" -->"))
        .context("unknown link version")?;
    let (kind, lang) = rest.split_once(' ').context("missing language")?;
    let r = Route::from_str(kind, false).map_err(|_| anyhow::anyhow!("unknown route"))?;
    let eol = if s[i..].starts_with(&format!("{first}\r\n")) {
        "\r\n"
    } else {
        "\n"
    };
    let it = lang == "it";
    let mut expected = block(r, it, eol);
    let outdated = !s[i..].starts_with(&expected);
    if outdated {
        expected = wrap(r, it, eol, &r.previous(it).context("edited block")?);
        ensure!(s[i..].starts_with(&expected), "edited block");
    }
    Ok(Some(Installed {
        route: r,
        it,
        original: format!("{}{}", &s[..i], &s[i + expected.len()..]),
        outdated,
    }))
}
fn parts(s: &str) -> Option<(&str, &str)> {
    let mut lines = s.split_inclusive('\n');
    let start = lines.next()?;
    if start.trim_end() != "---" {
        return None;
    }
    let mut end = start.len();
    for l in lines {
        end += l.len();
        if end > 32768 {
            return None;
        }
        if l.trim_end() == "---" && l.ends_with('\n') {
            let header = &s[..end];
            if !header.lines().any(|l| {
                l.strip_prefix("name: ")
                    .is_some_and(|s| !s.trim().is_empty())
            }) || route::description(header)
                .trim_matches(|c: char| c.is_whitespace() || "|>-+'\"".contains(c))
                .is_empty()
                || header.lines().filter(|l| l.starts_with("name:")).count() != 1
                || header
                    .lines()
                    .filter(|l| l.starts_with("description:"))
                    .count()
                    != 1
            {
                return None;
            }
            return Some((header, &s[end..]));
        }
    }
    None
}
fn insert(s: &str, r: Route, it: bool) -> Result<String> {
    let (head, body) = parts(s).context("missing frontmatter")?;
    // Put the small route near the top, before long manuals can be truncated.
    let mut index = head.len();
    for l in body.split_inclusive('\n').take(12) {
        if l.trim().is_empty() {
            index += l.len();
            continue;
        }
        if l.starts_with("# ") && l.ends_with('\n') {
            index += l.len()
        }
        break;
    }
    let eol = if head.starts_with("---\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    Ok(format!(
        "{}{}{}",
        &s[..index],
        block(r, it, eol),
        &s[index..]
    ))
}
fn analyze(key: &str, folder: &Path, opts: &Options, s: String, protected: bool) -> Result<Item> {
    let installed = match parse_block(&s) {
        Err(_) => {
            return Ok(Item::report(
                key,
                Status::Conflict,
                "Edited, duplicate or unknown link block. Preserve it and review manually",
            ));
        }
        Ok(v) => v,
    };
    let clean = installed
        .as_ref()
        .map_or(s.as_str(), |v| v.original.as_str());
    let Some((head, body)) = parts(clean) else {
        return Ok(Item::report(
            key,
            Status::Protected,
            "Unsupported or incomplete SKILL.md header",
        ));
    };
    let name = key.rsplit('/').next().unwrap();
    let purpose = route::classify(name, head, body);
    if protected {
        let mut it = Item::report(
            key,
            Status::Protected,
            "Bundled, externally managed or read-only. Use the central skill when relevant",
        );
        it.route = purpose.route;
        return Ok(it);
    }
    let removal = opts.action == Operation::Remove;
    let selector = !opts.only.is_empty();
    if let Some(Installed {
        route: r,
        it,
        original,
        outdated,
    }) = installed
    {
        let target = opts.route.unwrap_or(r);
        let mut item = Item::report(key, Status::Linked, "Verified managed guidance");
        item.route = Some(r);
        if removal {
            item.edit = Some(Change {
                folder: folder.to_owned(),
                before: s,
                after: original,
            });
        } else if r != target || outdated {
            item.status = Status::Ready;
            item.reason = if r != target {
                "Update the explicitly selected route"
            } else {
                "Refresh an unmodified managed link"
            };
            item.route = Some(target);
            item.instruction = Some(target.advice(it));
            item.edit = Some(Change {
                folder: folder.to_owned(),
                before: s,
                after: insert(&original, target, it)?,
            });
        }
        return Ok(item);
    }
    if s.contains(CORE)
        || s.to_ascii_lowercase().contains("agent-wake")
        || s.to_ascii_lowercase().contains("agent wake")
    {
        return Ok(Item::report(
            key,
            Status::Existing,
            "Existing reference. Review separately, never replace or duplicate it",
        ));
    }
    let resource = head.contains("source_repository:")
        || head.contains("source_path:")
        || head.contains("disable-model-invocation: true");
    let Some(chosen) = opts.route.or(purpose.route) else {
        return Ok(Item::report(key, Status::Skip, purpose.reason));
    };
    let it = route::language(head, body);
    let automatic = purpose.default && !resource;
    let status = if automatic || selector {
        Status::Ready
    } else {
        Status::Review
    };
    let reason = if opts.route.is_some() {
        "Explicit route for a reviewed skill"
    } else if resource {
        "Review its source of truth before selecting this skill"
    } else {
        purpose.reason
    };
    let mut item = Item::report(key, status, reason);
    item.route = Some(chosen);
    item.instruction = Some(chosen.advice(it));
    if status == Status::Ready && !removal {
        let after = insert(&s, chosen, it)?;
        ensure!(
            parse_block(&after)?.is_some_and(|p| p.original == s),
            "block round-trip failed"
        );
        if after.len() > file::LIMIT as usize {
            return Ok(Item::report(
                key,
                Status::Protected,
                "Result exceeds supported size",
            ));
        }
        item.edit = Some(Change {
            folder: folder.to_owned(),
            before: s,
            after,
        });
    }
    Ok(item)
}

// A dangling symlink to a manifest or a repository is still a reason to
// stop or protect that path. Never probe the target of such a link.
fn entry_present(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn vendor_skills(root: &Path) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    let manifest = root.join(".bundled_manifest");
    if entry_present(&manifest)? {
        for line in file::text(&manifest)?.lines().filter(|s| !s.is_empty()) {
            let (name, _) = line.split_once(':').context("unrecognized bundle index")?;
            let leaf = name.rsplit('/').next().context("missing bundle name")?;
            ensure!(!leaf.is_empty(), "empty bundle name");
            names.insert(leaf.to_owned());
        }
    }
    let hub = root.join(".hub");
    if entry_present(&hub)? {
        file::directory(&hub)?;
        let lock = hub.join("lock.json");
        if entry_present(&lock)? {
            let value: serde_json::Value = serde_json::from_str(&file::text(&lock)?)?;
            let installed = value["installed"]
                .as_object()
                .context("unrecognized hub index")?;
            for key in installed.keys() {
                names.insert(key.rsplit('/').next().unwrap().to_string());
            }
        }
    }
    Ok(names)
}
struct Scan<'a> {
    home: &'a Path,
    opts: &'a Options,
    items: Vec<Item>,
    shared: usize,
    visited: usize,
}
impl Scan<'_> {
    fn walk(
        &mut self,
        folder: &Path,
        prefix: &str,
        vendor: &BTreeSet<String>,
        levels: u8,
    ) -> Result<()> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(folder)? {
            let e = entry?;
            self.visited += 1;
            ensure!(
                self.visited <= MAX,
                "skill directory too large, review manually"
            );
            let Some(name) = e.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if valid_name(&name) && name != "agent-wake" {
                entries.push((name, e.file_type()?))
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, t) in entries {
            let p = folder.join(&name);
            let key = format!("{prefix}/{name}");
            if t.is_symlink() {
                let shared = alias(self.home, &p, &name);
                if shared && matches!(self.opts.client, Client::Codex | Client::Agents) {
                    self.shared += 1;
                    continue;
                }
                self.items.push(if shared {
                    Item::report(
                        &key,
                        Status::Shared,
                        "Shared .agents skill. Inspect or change it once via the agents key",
                    )
                } else {
                    Item::report(
                        &key,
                        Status::Protected,
                        "Link outside the supported personal skill tree",
                    )
                });
                continue;
            }
            if !t.is_dir() {
                continue;
            }
            if file::directory(&p).is_err() {
                self.items
                    .push(Item::report(&key, Status::Protected, "Unsafe directory"));
                continue;
            }
            let target = p.join("SKILL.md");
            let entry = match target.symlink_metadata() {
                Ok(value) => value,
                Err(err) if err.kind() == ErrorKind::NotFound => {
                    if levels > 1 && !entry_present(&p.join(".git"))? {
                        self.walk(&p, &key, vendor, levels - 1)?;
                    }
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let protected = vendor.contains(&name)
                || entry_present(&p.join(".git"))?
                || entry.mode() & 0o200 == 0;
            let item = match file::text(&target) {
                Ok(text) => analyze(&key, &p, self.opts, text, protected)?,
                Err(_) => Item::report(
                    &key,
                    Status::Protected,
                    "Unreadable, linked, unsafe or oversized skill",
                ),
            };
            self.items.push(item);
        }
        Ok(())
    }
}
// The first hash is the reviewed core shipped with this build. Other hashes
// name pristine earlier revisions. Never overwrite a customized core or use
// a Markdown file from a different checkout than the reviewed binary.
fn upgrade_core(home: &Path, client: Client) -> Result<()> {
    use sha2::{Digest, Sha256};
    let digest = |s: &str| hex::encode(Sha256::digest(s.as_bytes()));
    let mut hashes = include_str!("../packaging/skill-revisions.txt").lines();
    let release = file::text(&std::env::current_dir()?.join("SKILL.md"))?;
    ensure!(
        hashes.next() == Some(digest(&release).as_str()),
        "core skill and build differ, verify the source package"
    );
    let root = home.join(client.roots()[0].1);
    let folder = root.join("agent-wake");
    ensure!(checked_dir(home, &folder)?, "install the core skill first");
    ensure!(
        !entry_present(&folder.join(".git"))?
            && (client != Client::Hermes || !vendor_skills(&root)?.contains("agent-wake")),
        "preserving an independently managed core skill"
    );
    let installed = folder.join("SKILL.md");
    let current = file::text(&installed)?;
    let changed = current != release;
    if changed {
        let earlier = digest(&current);
        ensure!(
            hashes.any(|s| s == earlier),
            "preserving an unknown or customized core skill. Compare and merge it manually"
        );
        file::replace(&folder, &current, &release)?;
    }
    ensure!(
        file::text(&installed)? == release,
        "verify the installed core"
    );
    output!(
        "{}",
        serde_json::json!({"action":"upgrade","client":client,"modified":usize::from(changed),"ok":true})
    );
    Ok(())
}

pub fn run(home: &Path, opts: &Options) -> Result<()> {
    ensure!(
        !opts.table || opts.action == Operation::Plan,
        "--table is for plan only"
    );
    ensure!(
        opts.include.is_empty()
            || (opts.client == Client::Agents && opts.action != Operation::Upgrade),
        "--include requires agents plan, apply, check or remove"
    );
    file::directory(home)?;
    if opts.action == Operation::Upgrade {
        ensure!(
            opts.only.is_empty() && opts.route.is_none(),
            "core upgrade takes no skill selection"
        );
        return upgrade_core(home, opts.client);
    }
    ensure!(
        !matches!(opts.action, Operation::Remove) || opts.route.is_none(),
        "remove does not take a route"
    );
    let mut scan = Scan {
        home,
        opts,
        items: vec![],
        shared: 0,
        visited: 0,
    };
    let extras = opts.include.iter().copied().collect::<BTreeSet<_>>();
    let mut shadows = Vec::new();
    for (tag, suffix) in opts
        .client
        .roots()
        .iter()
        .copied()
        .chain(extras.into_iter().map(Personal::root))
    {
        let root = home.join(suffix);
        if !checked_dir(home, &root)? {
            continue;
        }
        // A client may prefer its own copy to the shared one. Do not guess
        // which skill will run or overwrite an independent installation.
        if opts.client == Client::Agents && tag != "agents" && opts.action != Operation::Remove {
            let local = root.join("agent-wake");
            if entry_present(&local)? && !alias(home, &local, "agent-wake") {
                shadows.push(Item::report(
                    &format!("{tag}/agent-wake"), Status::Conflict,
                    "A separate local Agent Wake skill may shadow the shared copy. Review it or omit this client",
                ));
            }
        }
        let vendor = if opts.client == Client::Hermes {
            vendor_skills(&root)?
        } else {
            BTreeSet::new()
        };
        scan.walk(
            &root,
            tag,
            &vendor,
            if opts.client == Client::Hermes { 2 } else { 1 },
        )?;
    }
    let selected = opts.only.iter().collect::<BTreeSet<_>>();
    if !selected.is_empty() {
        scan.items.retain(|v| selected.contains(&v.key));
        ensure!(
            scan.items.len() == selected.len(),
            "unknown key, run plan for the selected client"
        );
    }
    // A filtered selection cannot bypass a conflicting core in an included root.
    scan.items.extend(shadows);
    let core = core_ready(home, opts.client);
    let mut stats = BTreeMap::new();
    let mut changes = vec![];
    let mut conflicts = 0;
    let mut blocked = 0;
    for item in &scan.items {
        let status = serde_json::to_value(item.status)?;
        *stats
            .entry(status.as_str().unwrap().to_owned())
            .or_insert(0usize) += 1;
        if item.status == Status::Conflict {
            conflicts += 1
        }
        if !selected.is_empty()
            && (matches!(item.status, Status::Protected | Status::Shared)
                || (opts.action != Operation::Remove
                    && (item.status == Status::Skip
                        || (opts.route.is_some() && item.status == Status::Existing))))
        {
            blocked += 1
        }
        if let Some(edit) = &item.edit {
            changes.push((&item.key, edit))
        }
    }
    let writable = matches!(opts.action, Operation::Apply | Operation::Remove);
    let missing = !core && opts.action != Operation::Remove;
    let pending = opts.action == Operation::Check && !changes.is_empty();
    let ok = conflicts == 0 && blocked == 0 && !missing && !pending;
    let modified = if writable && ok {
        commit(home, &changes)?;
        changes.len()
    } else {
        0
    };
    if opts.table {
        output!(
            "Agent Wake   /   {}   /   {} skills   /   {} shared aliases",
            opts.client.to_possible_value().unwrap().get_name(),
            scan.items.len(),
            scan.shared
        );
        output!("{:10} {:10} {:32}  WHY", "DECISION", "EVENT", "LOCAL KEY");
        for item in &scan.items {
            let status = serde_json::to_value(item.status)?;
            output!(
                "{:10} {:10} {:32}  {}",
                status.as_str().unwrap(),
                item.route.map_or("-", Route::tag),
                item.key,
                item.reason
            );
        }
        output!(
            "Preview only. {} ready, {} conflicts, {} blocked selections. Core skill {}.",
            changes.len(),
            conflicts,
            blocked,
            if core { "detected" } else { "missing" }
        );
        output!(
            "Use --only KEY to select a skill. Run plan without --table to inspect the exact text."
        );
        return Ok(());
    }
    let report = serde_json::json!({
        "client":opts.client, "action":opts.action, "core":core,
        "summary":stats, "shared_aliases":scan.shared, "items":scan.items,
        "affected":changes.iter().map(|(key,_)|*key).collect::<Vec<_>>(),
        "modified":modified, "selectable":conflicts==0&&blocked==0, "ok":ok
    });
    output!("{}", serde_json::to_string(&report)?);
    if opts.action != Operation::Plan {
        ensure!(
            !missing,
            "install the Agent Wake skill for this client first"
        );
        ensure!(
            conflicts == 0,
            "skill link conflict, inspect plan or limit the selection"
        );
        ensure!(
            blocked == 0,
            "selection includes a protected or unsupported skill"
        );
        ensure!(!pending, "recommended link missing or out of date");
    }
    Ok(())
}
fn commit(home: &Path, changes: &[(&String, &Change)]) -> Result<()> {
    let save = |edit: &Change, before: &str, after: &str| -> Result<()> {
        ensure!(checked_dir(home, &edit.folder)?, "skill folder disappeared");
        file::replace(&edit.folder, before, after)
    };
    for (i, (key, e)) in changes.iter().enumerate() {
        if let Err(error) = save(e, &e.before, &e.after) {
            let mut undo_failed = vec![];
            for (key, prior) in changes[..i].iter().rev() {
                if save(prior, &prior.after, &prior.before).is_err() {
                    undo_failed.push(*key)
                }
            }
            if !undo_failed.is_empty() {
                bail!(
                    "failure at {key}, review changed skills {undo_failed:?} before retrying: {error}"
                )
            }
            return Err(error)
                .with_context(|| format!("could not update {key}, earlier changes reverted"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod migration {
    use super::*;
    #[test]
    fn previously_managed_links_upgrade_exactly_and_preserve_other_edits() -> Result<()> {
        for route in [Route::Chat, Route::Mail, Route::Job, Route::Download] {
            for it in [false, true] {
                for eol in ["\r\n", "\n"] {
                    let original = format!(
                        "---{eol}name: sample{eol}description: local guide{eol}---{eol}# Local{eol}User notes.{eol}"
                    );
                    let current = insert(&original, route, it)?;
                    let old = route.previous(it).unwrap();
                    let before = current.replace(&route.advice(it), &old);
                    let parsed = parse_block(&before)?.unwrap();
                    ensure!(parsed.outdated && parsed.original == original);
                    let upgraded = insert(&parsed.original, route, it)?;
                    ensure!(upgraded == current && !parse_block(&upgraded)?.unwrap().outdated);
                    ensure!(parse_block(&before.replace(&old, &format!("{old}!"))).is_err());
                }
            }
        }
        Ok(())
    }
}
