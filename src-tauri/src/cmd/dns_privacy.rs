mod decision;
pub mod probe;

use crate::{
    config::{
        Config,
        dns::{DnsBatch, DnsOverrides},
        profiles::PROFILE_WRITE_LOCK,
        snapshot::{capture_files, restore_files},
    },
    constants::files,
    core::{CoreManager, handle::Handle},
    dns_privacy::{ListenerCheck, Options, Plan, optimize},
    utils::{dirs, help, yaml_emitter},
};
use anyhow::{Context as _, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use clash_verge_draft::DraftTransaction;
use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Value};
use sha2::{Digest as _, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Mutex,
};

#[derive(Serialize)]
struct Profile {
    uid: String,
    name: String,
    current: bool,
    enabled: bool,
    pinned: bool,
    special: bool,
    pending: bool,
    original: Mapping,
    before: Mapping,
    after: Mapping,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    token: String,
    profiles: Vec<Profile>,
    shared_changed: bool,
    plan: Plan,
    runtime: Option<Plan>,
    verified: bool,
}

#[derive(Deserialize)]
pub struct Choice {
    uid: String,
    enabled: bool,
}

#[derive(Serialize)]
pub struct Report {
    listener_unverified: bool,
    saved: Vec<String>,
    runtime: Option<Plan>,
    verified: bool,
}

struct Batch {
    store: DnsOverrides,
    original: DnsBatch,
    tun: Mapping,
    preview: Preview,
    previous: Mapping,
    template: Mapping,
}

// Only acknowledge the exact runtime we saw loaded in this core generation.
static CONFIRMED: Mutex<Option<String>> = Mutex::new(None);

fn sections(mapping: &Mapping) -> Mapping {
    let mut result = Mapping::new();
    for key in ["dns", "hosts"] {
        if let Some(value) = mapping.get(key) {
            result.insert(key.into(), value.clone());
        }
    }
    result
}

fn overlay(original: &Mapping, shared: &Mapping) -> Mapping {
    let mut output = original.clone();
    for (key, value) in sections(shared) {
        output.insert(key, value);
    }
    output
}

fn parse_profile(text: &str, path: &Path) -> Result<Mapping> {
    let (_, mut value) = help::short_id_tolerant(text, path)?;
    value.apply_merge()?;
    let config = value.as_mapping().context("invalid profile")?;
    ensure!(
        !config.is_empty()
            && ["dns", "hosts"]
                .iter()
                .all(|key| config.get(*key).is_none_or(Value::is_mapping))
    );
    Ok(sections(config))
}

async fn runtime_state() -> Result<(Option<Plan>, Option<String>)> {
    let runtime = Config::runtime().await.data_arc();
    let Some(config) = runtime.config.as_ref() else {
        return Ok((None, None));
    };
    let tun = config
        .get("tun")
        .and_then(Value::as_mapping)
        .cloned()
        .unwrap_or_default();
    let signature = Sha256::digest(serde_yaml_ng::to_string(config)?.as_bytes());
    let key = CoreManager::global()
        .active_generation()
        .map(|generation| format!("{generation}-{}", STANDARD.encode(signature)));
    Ok((Some(optimize(&sections(config), &tun, &Options::default())), key))
}

async fn scan_profiles(
    directory: &Path,
    profiles: &crate::config::IProfiles,
    original: &DnsBatch,
    shared: &Mapping,
    updated: &Mapping,
    mut digest: Sha256,
) -> Result<(Vec<Profile>, String)> {
    let mut rows = vec![];
    let mut seen = HashSet::new();
    for item in profiles.items.iter().flatten() {
        // Include merge files and scripts in freshness checks without executing them.
        let file = item
            .file
            .as_deref()
            .map(Path::new)
            .filter(|path| path.file_name() == Some(path.as_os_str()));
        let content = if let Some(path) = file {
            tokio::fs::read_to_string(directory.join(path)).await.ok()
        } else {
            None
        };
        digest.update([u8::from(content.is_some())]);
        digest.update(Sha256::digest(content.as_deref().unwrap_or_default().as_bytes()));
        if !matches!(item.itype.as_deref(), Some("local" | "remote")) {
            continue;
        }
        let uid = item.uid.as_deref().context("missing uid")?;
        ensure!(seen.insert(uid));
        let parsed = content
            .as_deref()
            .zip(file)
            .and_then(|(text, path)| parse_profile(text, path).ok());
        let pending = parsed.is_none();
        let source = parsed.unwrap_or_default();
        let (enabled, pinned, custom) = if pending {
            let enabled = original.may_be_enabled(uid);
            (enabled, original.snapshot(uid).filter(|_| enabled).cloned(), false)
        } else {
            let state = original.inspect(uid, &source)?;
            (state.enabled, state.pinned, state.source.is_some())
        };
        let special = pinned.is_some()
            || custom
            || source.get("hosts").and_then(Value::as_mapping).is_some_and(|hosts| {
                !hosts.is_empty()
                    && shared
                        .get("hosts")
                        .is_some_and(|new| new != &Value::Mapping(hosts.clone()))
            });
        rows.push(Profile {
            uid: uid.to_owned(),
            name: item.name.as_deref().unwrap_or(uid).to_owned(),
            current: profiles.current.as_deref() == Some(uid),
            enabled,
            pinned: pinned.is_some(),
            special,
            pending,
            before: if enabled {
                overlay(&source, pinned.as_ref().unwrap_or(shared))
            } else {
                source.clone()
            },
            after: overlay(&source, updated),
            original: source,
        });
    }
    ensure!(profiles.current.is_none() || rows.iter().any(|row| row.current));
    Ok((rows, STANDARD.encode(digest.finalize())))
}

fn parse_template(text: &str) -> Result<Mapping> {
    let mut shared = serde_yaml_ng::from_str::<Mapping>(text)?;
    if !shared.contains_key("dns") {
        // Older versions stored the bare DNS section.
        let hosts = shared.remove("hosts");
        ensure!(
            !shared.is_empty()
                && shared.keys().all(|key| matches!(
                    key.as_str(),
                    Some(
                        "enable"
                            | "listen"
                            | "ipv6"
                            | "ipv6-timeout"
                            | "prefer-h3"
                            | "respect-rules"
                            | "use-hosts"
                            | "use-system-hosts"
                            | "enhanced-mode"
                            | "fake-ip-range"
                            | "fake-ip-range6"
                            | "fake-ip-filter"
                            | "fake-ip-filter-mode"
                            | "fake-ip-ttl"
                            | "cache-algorithm"
                            | "cache-max-size"
                            | "nameserver"
                            | "default-nameserver"
                            | "fallback"
                            | "fallback-filter"
                            | "nameserver-policy"
                            | "proxy-server-nameserver"
                            | "proxy-server-nameserver-policy"
                            | "direct-nameserver"
                            | "direct-nameserver-follow-policy"
                    )
                ))
        );
        let dns = std::mem::take(&mut shared);
        if let Some(hosts) = hosts {
            shared.insert("hosts".into(), hosts);
        }
        shared.insert("dns".into(), dns.into());
    }
    ensure!(shared.get("dns").is_some_and(Value::is_mapping) && shared.get("hosts").is_none_or(Value::is_mapping));
    Ok(shared)
}

async fn inspect(options: &Options) -> Result<Batch> {
    let home = dirs::app_home_dir()?;
    let verge = Config::verge().await.data_arc();
    let store = DnsOverrides::new(&home, verge.enable_dns_settings.unwrap_or(false));
    let original = store.load().await?;
    let clash = Config::clash().await.data_arc();
    let mut tun = clash
        .0
        .get("tun")
        .and_then(Value::as_mapping)
        .cloned()
        .unwrap_or_default();
    let active = verge.enable_tun_mode.unwrap_or(false) && !Config::tun_suppressed_for_session();
    tun.insert("enable".into(), active.into());
    let text = tokio::fs::read_to_string(home.join(files::DNS_CONFIG)).await?;
    let shared = parse_template(&text)?;
    let mut plan = optimize(&shared, &tun, options);
    let shared_changed = shared != plan.shared;

    let profiles = Config::profiles().await.data_arc();
    let mut digest = Sha256::new();
    let (runtime, key) = runtime_state().await?;
    let verified = key.is_some() && CONFIRMED.lock().is_ok_and(|confirmed| *confirmed == key);
    digest.update(serde_yaml_ng::to_string(&(
        options,
        &original,
        &tun,
        verge.enable_system_proxy,
        verge.get_valid_clash_core(),
        &key,
        &profiles.current,
        &profiles.items,
    ))?);
    digest.update(Sha256::digest(text.as_bytes()));
    // Never send unrelated top-level settings to the webview.
    let (rows, token) = scan_profiles(
        &dirs::app_profiles_dir()?,
        &profiles,
        &original,
        &shared,
        &plan.shared,
        digest,
    )
    .await?;
    let template = std::mem::take(&mut plan.shared);
    plan.shared = sections(&template);
    Ok(Batch {
        store,
        original,
        tun,
        preview: Preview {
            token,
            profiles: rows,
            shared_changed,
            plan,
            runtime,
            verified,
        },
        previous: sections(&shared),
        template,
    })
}

#[tauri::command]
pub async fn get_dns_privacy_preview(options: Options) -> Result<Preview, &'static str> {
    let _profile = PROFILE_WRITE_LOCK.lock().await;
    let _config = Config::lock_config_write().await;
    inspect(&options).await.map(|batch| batch.preview).map_err(|_| "failed")
}

impl Batch {
    fn stage(&self, choices: Vec<Choice>) -> Result<(DnsBatch, Vec<String>), &'static str> {
        let mut requested = HashMap::new();
        for choice in choices {
            if requested.insert(choice.uid, choice.enabled).is_some() {
                return Err("confirmation");
            }
        }
        let mut next = self.original.clone();
        let mut saved = vec![];
        for profile in &self.preview.profiles {
            let state = decision::State {
                special: profile.special,
                enabled: profile.enabled,
                current: profile.current,
                pending: profile.pending,
                pinned: profile.pinned,
            };
            use decision::Action;
            let uid = &profile.uid;
            match state.decide(self.preview.shared_changed, requested.remove(uid))? {
                Action::PinPrevious => next.pin(uid, &profile.original, &self.previous).map_err(|_| "failed")?,
                Action::SetEnabled(enabled) => {
                    next.set_enabled(uid, &profile.original, enabled)
                        .map_err(|_| "failed")?;
                    saved.push(uid.clone());
                }
                Action::Skip => {
                    // Clear invalidated confirmations so an old policy cannot silently reactivate.
                    if !profile.pending && !profile.enabled && self.original.may_be_enabled(uid) {
                        next.set_enabled(uid, &profile.original, false).map_err(|_| "failed")?;
                    }
                    if !profile.special && self.preview.shared_changed && profile.enabled {
                        saved.push(uid.clone());
                    }
                }
            }
        }
        if !requested.is_empty() {
            return Err("confirmation");
        }
        Ok((next, saved))
    }
}

#[tauri::command]
pub async fn apply_dns_privacy(options: Options, token: String, choices: Vec<Choice>) -> Result<Report, &'static str> {
    let _profile = PROFILE_WRITE_LOCK.lock().await;
    let _config = Config::lock_config_write().await;
    let mut guard = CoreManager::global().begin_config_batch().ok_or("busy")?;
    let batch = inspect(&options).await.map_err(|_| "stale")?;
    decision::check_token(&token, &batch.preview.token)?;
    let (next, saved) = batch.stage(choices)?;
    let tun_changed = batch.tun != batch.preview.plan.tun;
    let home = dirs::app_home_dir().map_err(|_| "failed")?;
    let dns = home.join(files::DNS_CONFIG);
    let runtime = home.join(files::RUNTIME_CONFIG);
    let mut paths = vec![batch.store.path().to_owned()];
    if tun_changed {
        paths.push(dirs::clash_path().map_err(|_| "failed")?);
    }
    if batch.preview.shared_changed {
        paths.push(dns.clone());
    }
    let snapshots = capture_files(&paths).await.map_err(|_| "failed")?;
    let previous = capture_files(std::slice::from_ref(&runtime))
        .await
        .map_err(|_| "failed")?;
    let clash = Config::clash().await;
    let transaction = DraftTransaction::begin(vec![&clash]).map_err(|_| "busy")?;
    let mut listener = ListenerCheck::Inactive;
    batch
        .store
        .save_batch(&batch.original, &next)
        .await
        .map_err(|_| "failed")?;
    let result: Result<()> = async {
        if batch.preview.shared_changed {
            let yaml = yaml_emitter::to_mihomo_config_string(&batch.template)?;
            help::save_bytes(&dns, yaml.as_bytes()).await?;
        }
        if tun_changed {
            clash.edit_draft(|config| {
                let mut tun = batch.preview.plan.tun.clone();
                // The runtime enable flag comes from Verge and is never switched by this command.
                if let Some(value) = config
                    .0
                    .get("tun")
                    .and_then(Value::as_mapping)
                    .and_then(|tun| tun.get("enable"))
                {
                    tun.insert("enable".into(), value.clone());
                } else {
                    tun.remove("enable");
                }
                config.0.insert("tun".into(), tun.into());
            });
            clash.latest_arc().save_config().await?;
        }
        guard
            .reload(|current, next| {
                listener = crate::dns_privacy::check_listener(
                    current.config.as_ref(),
                    next.config.as_ref().context("missing runtime")?,
                );
                ensure!(listener != ListenerCheck::Conflict);
                Ok(())
            })
            .await?;
        Ok(())
    }
    .await;
    if result.is_err() {
        transaction.rollback();
        let mut restored = restore_files(&snapshots).await.is_ok();
        if guard.file_touched() {
            let runtime_restored = restore_files(&previous).await.is_ok()
                && (!guard.live_touched() || guard.restore_runtime(runtime).await.is_ok());
            restored &= runtime_restored;
        }
        if guard.live_touched()
            && let Ok(mut confirmed) = CONFIRMED.lock()
        {
            *confirmed = None;
        }
        if listener == ListenerCheck::Conflict && restored {
            return Err("listenConflict");
        }
        return Err(if restored { "restored" } else { "restoreFailed" });
    }
    transaction.commit();
    let (runtime, key) = runtime_state().await.unwrap_or_default();
    let verified = key.is_some();
    if let Ok(mut confirmed) = CONFIRMED.lock() {
        *confirmed = key;
    }
    Handle::refresh_clash();
    Ok(Report {
        listener_unverified: listener == ListenerCheck::Unverified,
        saved,
        verified,
        runtime,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn partial_rollback_reports_failure_and_still_restores_other_files() -> Result<()> {
        let home = tempfile::tempdir()?;
        let dns = home.path().join("template");
        let switches = home.path().join("switches");
        tokio::fs::write(&dns, b"old").await?;
        let snapshots = capture_files(&[switches.clone(), dns.clone()]).await?;
        tokio::fs::write(&dns, b"new").await?;
        tokio::fs::create_dir(&switches).await?;
        assert!(restore_files(&snapshots).await.is_err());
        assert_eq!(tokio::fs::read(&dns).await?, b"old");
        tokio::fs::remove_dir(&switches).await?;
        tokio::fs::write(&switches, b"created").await?;
        restore_files(&snapshots).await?;
        assert!(!switches.exists());
        Ok(())
    }

    #[test]
    fn preview_preserves_legacy_hosts_and_rejects_unrelated_data() -> Result<()> {
        let shared = parse_template("nameserver: [system]\nhosts: {corp: 127.0.0.1}")?;
        assert_eq!(shared["hosts"]["corp"], "127.0.0.1");
        assert!(parse_template("nameserver: [system]\nsecret: private").is_err());
        Ok(())
    }
    #[test]
    fn preview_rejects_malformed_sections_and_omits_non_dns_data() -> Result<()> {
        let path = Path::new("synthetic.yaml");
        assert!(parse_profile("dns: invalid", path).is_err());
        let profile = parse_profile(
            "proxies: [{name: private}]\ndns: {nameserver-policy: {internal: [system]}}",
            path,
        )?;
        assert!(DnsBatch::default().inspect("one", &profile)?.source.is_some());
        assert!(!profile.contains_key("proxies"));
        Ok(())
    }

    #[tokio::test]
    async fn preview_scans_local_and_remote_copies_without_writing_or_switching() -> Result<()> {
        let root = tempfile::tempdir()?;
        let home = root.path();
        let store = DnsOverrides::new(home, false);
        let original = store.load().await?;
        let profiles: crate::config::IProfiles = serde_yaml_ng::from_str(
            "current: one
items:
  - {uid: one, file: one.yaml, type: local}
  - {uid: two, file: two.yaml, type: remote}
  - {uid: three, file: absent.yaml, type: remote}",
        )?;
        tokio::fs::write(home.join("one.yaml"), "proxies: []").await?;
        tokio::fs::write(home.join("two.yaml"), "dns: {nameserver-policy: {internal: [system]}}").await?;
        let shared = serde_yaml_ng::from_str("dns: {enable: true}")?;
        let plan = optimize(&shared, &Mapping::new(), &Options::default());
        let scan = || scan_profiles(home, &profiles, &original, &shared, &plan.shared, Sha256::new());
        let (rows, first) = scan().await?;
        assert!(rows[0].current && !rows[0].special);
        assert!(rows[1].special && !rows[1].enabled && !rows[1].current);
        assert!(rows[2].pending);
        assert!(!store.path().exists());
        assert_eq!(profiles.current.as_deref(), Some("one"));
        tokio::fs::write(home.join("two.yaml"), "rules: []").await?;
        let (changed, second) = scan().await?;
        assert!(!changed[1].special);
        assert_eq!(decision::check_token(&first, &second), Err("stale"));
        let batch = Batch {
            store,
            original,
            tun: Mapping::new(),
            previous: sections(&shared),
            template: shared,
            preview: Preview {
                profiles: rows,
                token: first,
                plan,
                shared_changed: true,
                runtime: None,
                verified: false,
            },
        };
        let (next, saved) = batch.stage(vec![]).map_err(anyhow::Error::msg)?;
        assert_eq!(saved, ["one"]);
        assert!(next.may_be_enabled("one"));
        assert!(!next.may_be_enabled("two"));
        assert!(!next.may_be_enabled("three"));
        assert!(!batch.store.path().exists());
        Ok(())
    }
    #[tokio::test]
    async fn default_optimization_keeps_special_overrides_across_template_edits() -> Result<()> {
        let root = tempfile::tempdir()?;
        let home = root.path();
        let store = DnsOverrides::new(home, false);
        let profiles = serde_yaml_ng::from_str("items: [{uid: one, file: one.yaml, type: local}]")?;
        let text = "dns: {nameserver-policy: {corp: [system]}}";
        tokio::fs::write(home.join("one.yaml"), text).await?;
        let source = serde_yaml_ng::from_str(text)?;
        let mut original = store.load().await?;
        original.set_enabled("one", &source, true)?;
        store.save_batch(&store.load().await?, &original).await?;
        let old = parse_template("nameserver: [system]\nhosts: {corp: 127.0.0.1}")?;
        let plan = optimize(&old, &Mapping::new(), &Options::default());
        let (profiles_before, token) =
            scan_profiles(home, &profiles, &original, &old, &plan.shared, Sha256::new()).await?;
        let batch = Batch {
            store,
            original,
            tun: Mapping::new(),
            previous: old.clone(),
            template: plan.shared.clone(),
            preview: Preview {
                profiles: profiles_before,
                token,
                plan,
                shared_changed: true,
                runtime: None,
                verified: false,
            },
        };
        let (next, saved) = batch.stage(vec![]).map_err(anyhow::Error::msg)?;
        assert!(saved.is_empty());
        batch.store.save_batch(&batch.original, &next).await?;
        let reopened = batch.store.load().await?;
        let edited = parse_template("dns: {enable: true}\nhosts: {corp: 127.0.0.2}")?;
        let (rows, _) = scan_profiles(home, &profiles, &reopened, &edited, &edited, Sha256::new()).await?;
        assert_eq!(rows[0].before, old);
        assert!(rows[0].enabled && rows[0].pinned && rows[0].special);
        let mut repeated = batch;
        repeated.original = reopened;
        repeated.preview.profiles = rows;
        repeated.previous = edited;
        let (kept, _) = repeated.stage(vec![]).map_err(anyhow::Error::msg)?;
        assert_eq!(kept.snapshot("one"), Some(&old));
        for enabled in [true, false] {
            let (chosen, _) = repeated
                .stage(vec![Choice {
                    uid: "one".into(),
                    enabled,
                }])
                .map_err(anyhow::Error::msg)?;
            assert!(chosen.snapshot("one").is_none());
            assert_eq!(chosen.enabled("one", &source)?, enabled);
        }
        assert_eq!(tokio::fs::read_to_string(home.join("one.yaml")).await?, text);
        Ok(())
    }
}
