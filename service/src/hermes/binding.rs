//! Bind one existing oneshot. Hermes owns authentication. Never import a
//! credential, interpolate an endpoint on the command line or infer a provider
//! from a model name. A receipt alone is not a policy check.
use super::*;
use agent_wake::turn::hermes_profile as directory;
use sha2::{Digest, Sha256};

#[derive(clap::Args, Default)]
pub(crate) struct Options {
    /// Exact existing Hermes profile. Defaults to the root profile, never the last active one.
    #[arg(long)]
    hermes_profile: Option<String>,
    /// Require this provider on the existing session. This never changes its provider.
    #[arg(long)]
    hermes_provider: Option<String>,
    /// Explicitly accept possible charges for this provider on each wake.
    #[arg(long, requires = "hermes_provider")]
    hermes_allow_metered: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    profile: String,
    digest: String,
    metered: bool,
}

pub(super) struct Route {
    pub db: Connection,
    pub model: String,
    pub provider: String,
    pub cost: String,
    pub included: bool,
    pub pin: Binding,
}

fn name(raw: &str) -> bool {
    (1..=64).contains(&raw.len())
        && raw.as_bytes()[0].is_ascii_alphanumeric()
        && raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
}

fn model_id(raw: &str) -> bool {
    (1..=192).contains(&raw.len())
        && raw.as_bytes()[0].is_ascii_alphanumeric()
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/:".contains(&b))
        && !raw.contains("..")
        && !raw.contains("//")
}

// Endpoint text comes only from the user's local Hermes receipt. Never pass
// it to a child, log or watch file. Reject private proxies and ambiguous URLs.
fn endpoint(raw: &str) -> bool {
    let Some(rest) = raw.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or_default();
    raw.len() <= 512
        && host.contains('.')
        && host.split('.').all(|part| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-./".contains(&b))
        && !rest.contains("..")
        && !rest.contains("//")
}

impl Binding {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            name(&self.profile)
                && self.digest.len() == 64
                && self
                    .digest
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "invalid Hermes binding"
        );
        Ok(())
    }
    pub(super) fn profile(&self) -> &str {
        &self.profile
    }
    pub(super) fn directory(&self, home: &Path) -> Result<PathBuf> {
        directory(home, &self.profile)
    }
}

fn read(home: &Path, cwd: &Path, id: &str, profile: &str, metered: bool) -> Result<Route> {
    identity(id)?;
    let file = directory(home, profile)?.join("state.db");
    let entry = fs::symlink_metadata(&file)?;
    let db = sources::read_db(&file)?;
    db.execute_batch("BEGIN")?;
    let (model, directory, provider, base, mode, cost, started) = db
        .query_row(
            "SELECT model,cwd,billing_provider,billing_base_url,coalesce(billing_mode,''),
                cost_status,cast(started_at AS TEXT)
         FROM sessions WHERE id=?1 AND source='oneshot' AND archived=0
           AND (model_config IS NULL OR (json_valid(model_config) AND
            (json_type(model_config,'$.gateway_runtime') IS NULL OR
             (json_extract(model_config,'$.gateway_runtime.provider')=billing_provider
              AND json_extract(model_config,'$.gateway_runtime.fallback_active')=0
              AND json_extract(model_config,'$.gateway_runtime.base_url')=billing_base_url))))",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            },
        )
        .context(
            "use a completed local Hermes oneshot with a consistent provider and billing record",
        )?;
    let current = fs::symlink_metadata(&file)?;
    ensure!(
        entry.dev() == current.dev() && entry.ino() == current.ino(),
        "Hermes index changed"
    );
    ensure!(
        name(&provider)
            && !matches!(
                provider.as_str(),
                "auto" | "custom" | "unknown" | "local" | "default"
            )
            && model_id(&model)
            && endpoint(&base),
        "use a named native provider or the provider-independent wait target"
    );
    ensure!(
        Path::new(&directory).is_absolute()
            && Path::new(&directory).canonicalize()? == cwd.canonicalize()?,
        "use the original Hermes session workspace"
    );
    let google_ultra = provider == "google-ai-ultra";
    let included = (mode == "subscription_included" && cost == "included")
        || (google_ultra && mode.is_empty() && matches!(cost.as_str(), "estimated" | "included"));
    if provider == "openai-codex" {
        ensure!(
            included && base == "https://chatgpt.com/backend-api/codex",
            "unexpected subscription endpoint or billing status"
        );
    }
    if google_ultra {
        ensure!(
            profile != "default",
            "google-ai-ultra requires a dedicated Hermes profile (e.g. --hermes-profile wake) because --safe-mode disables plugins"
        );
        ensure!(
            included && base == "https://generativelanguage.googleapis.com/v1beta",
            "unexpected subscription endpoint or billing status"
        );
    }
    ensure!(
        included
            || metered
                && mode != "subscription_included"
                && matches!(cost.as_str(), "actual" | "estimated" | "unknown"),
        "subscription not confirmed. Use --target wait or explicitly authorize a metered provider"
    );
    // Bind to the exact profile, workspace, session instance, billing class,
    // model and endpoint, without copying routing metadata into watch files.
    let digest = hex::encode(Sha256::digest(serde_json::to_vec(&(
        "hermes-v1",
        profile,
        id,
        entry.dev(),
        entry.ino(),
        directory,
        started,
        &provider,
        &model,
        base,
        mode,
        &cost,
        metered,
    ))?));
    let pin = Binding {
        profile: profile.into(),
        digest,
        metered,
    };
    Ok(Route {
        db,
        provider,
        model,
        cost,
        included,
        pin,
    })
}

impl Options {
    pub fn bind(
        &self,
        home: &Path,
        cwd: &Path,
        id: &str,
        target: Target,
    ) -> Result<Option<Binding>> {
        if target != Target::Hermes {
            ensure!(
                self.hermes_profile.is_none()
                    && self.hermes_provider.is_none()
                    && !self.hermes_allow_metered,
                "Hermes options require --target hermes"
            );
            return Ok(None);
        }
        let route = self.inspect(home, cwd, id)?;
        Ok(Some(route.pin))
    }
    fn inspect(&self, home: &Path, cwd: &Path, id: &str) -> Result<Route> {
        path(home)?;
        let route = read(
            home,
            cwd,
            id,
            self.hermes_profile.as_deref().unwrap_or("default"),
            self.hermes_allow_metered,
        )?;
        ensure!(
            self.hermes_provider
                .as_ref()
                .is_none_or(|s| s == &route.provider)
                && (!self.hermes_allow_metered || self.hermes_provider.is_some()),
            "Hermes provider mismatch"
        );
        Ok(route)
    }
    pub fn check(&self, home: &Path, id: &str) -> Result<()> {
        let route = self.inspect(home, &std::env::current_dir()?, id)?;
        output!(
            "{}",
            serde_json::json!({"ok":true,"included":route.included,
            "named_profile":route.pin.profile!="default","invoked":false})
        );
        Ok(())
    }
}

pub(super) fn session(home: &Path, job: &Job) -> Result<Route> {
    let Some(pin) = job.hermes.as_ref() else {
        // Compatibility is deliberately limited to what old records authorized.
        let route = read(home, &job.cwd, &job.session, "default", false)?;
        ensure!(
            route.provider == "openai-codex" && route.model.starts_with("gpt-"),
            "re-register this legacy Hermes route"
        );
        return Ok(route);
    };
    pin.validate()?;
    let route = read(home, &job.cwd, &job.session, &pin.profile, pin.metered)?;
    ensure!(
        route.pin == *pin,
        "Hermes route changed. Check the profile before registering again"
    );
    Ok(route)
}
