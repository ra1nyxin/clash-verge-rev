use crate::utils::help;
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use clash_verge_dns_policy::{DnsOverrideState, ProfileDnsSettings, dns_override_source};
use ring::digest;
use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use tokio::sync::Mutex;

pub(crate) fn is_legacy_dns_key(key: &str) -> bool {
    matches!(
        key,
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
            | "cache-size"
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
}

static DNS_WRITE: Mutex<()> = Mutex::const_new(());

#[derive(Serialize)]
pub struct DnsOverride {
    pub uid: String,
    pub enabled: bool,
    #[serde(skip)]
    pub invalidated: bool,
    pub source: Option<String>,
    #[serde(serialize_with = "has_snapshot")]
    pub pinned: Option<Mapping>,
}

fn has_snapshot<S: serde::Serializer>(value: &Option<Mapping>, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_bool(value.is_some())
}

// The initial runtime can be generated before the webview subscribes.
static PENDING_NOTICE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn take_notice() -> bool {
    PENDING_NOTICE.swap(false, std::sync::atomic::Ordering::Relaxed)
}

impl DnsOverride {
    pub fn notify_if_disabled(&self) {
        if self.invalidated {
            PENDING_NOTICE.store(true, std::sync::atomic::Ordering::Relaxed);
            crate::core::handle::Handle::notice_message("dns_override::disabled", "");
        }
    }
}

pub(crate) struct DnsOverrides {
    path: PathBuf,
    legacy_enabled: bool,
}

fn legacy_source(uid: &str, config: &Mapping) -> Result<Option<String>> {
    let Some(dns) = config.get("dns").and_then(Value::as_mapping) else {
        return Ok(None);
    };
    let mut fields = Mapping::new();
    for key in [
        "proxy-server-nameserver",
        "proxy-server-nameserver-policy",
        "nameserver-policy",
    ] {
        if let Some(value) = dns.get(key)
            && match value {
                Value::Sequence(list) => !list.is_empty(),
                Value::Mapping(map) => !map.is_empty(),
                Value::String(text) => !text.trim().is_empty(),
                _ => false,
            }
        {
            fields.insert(key.into(), value.clone());
        }
    }
    if fields.is_empty() {
        return Ok(None);
    }
    let mut canonical = serde_json::to_value((uid, fields))?;
    canonical.sort_all_objects();
    let hash = digest::digest(&digest::SHA256, &serde_json::to_vec(&canonical)?);
    Ok(Some(STANDARD.encode(hash.as_ref())))
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct Entry {
    #[serde(flatten)]
    policy: ProfileDnsSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pinned: Option<Mapping>,
}

#[derive(Clone, Default, PartialEq, Serialize)]
pub(crate) struct DnsBatch {
    legacy_enabled: bool,
    settings: BTreeMap<String, Entry>,
}

impl DnsBatch {
    pub fn may_be_enabled(&self, uid: &str) -> bool {
        self.settings
            .get(uid)
            .map_or(self.legacy_enabled, |entry| entry.policy.enabled)
    }

    pub fn inspect(&self, uid: &str, profile: &Mapping) -> Result<DnsOverride> {
        Ok(self.evaluate(uid, profile)?.0)
    }

    fn evaluate(&self, uid: &str, profile: &Mapping) -> Result<(DnsOverride, Option<ProfileDnsSettings>)> {
        let source = dns_override_source(uid, profile)?;
        let mut requested = self
            .settings
            .get(uid)
            .map(|entry| entry.policy.clone())
            .unwrap_or(ProfileDnsSettings {
                enabled: self.legacy_enabled,
                confirmation: None,
            });
        // A pre-migration confirmation is only valid for this UID and this exact policy.
        if source.is_some()
            && requested.enabled
            && requested.confirmation.as_ref().is_some_and(|saved| saved.len() == 44)
            && requested.confirmation == legacy_source(uid, profile)?
        {
            requested.confirmation.clone_from(&source);
        }
        let state = DnsOverrideState::new(uid, source, requested.clone());
        let change = state.reconcile(&requested, self.settings.contains_key(uid));
        Ok((
            DnsOverride {
                uid: uid.to_owned(),
                enabled: state.enabled(),
                invalidated: state.auto_disabled(),
                pinned: self.snapshot(uid).filter(|_| state.enabled()).cloned(),
                source: state.into_source(),
            },
            change,
        ))
    }

    pub fn enabled(&self, uid: &str, profile: &Mapping) -> Result<bool> {
        Ok(self.inspect(uid, profile)?.enabled)
    }

    pub fn snapshot(&self, uid: &str) -> Option<&Mapping> {
        self.settings.get(uid)?.pinned.as_ref()
    }

    pub fn pin(&mut self, uid: &str, profile: &Mapping, shared: &Mapping) -> Result<()> {
        ensure!(self.enabled(uid, profile)?);
        self.set_enabled(uid, profile, true)?;
        if let Some(entry) = self.settings.get_mut(uid) {
            entry.pinned = Some(shared.clone());
        }
        Ok(())
    }

    // The batch caller must collect consent for each special profile before staging it.
    pub fn set_enabled(&mut self, uid: &str, profile: &Mapping, enabled: bool) -> Result<()> {
        let source = dns_override_source(uid, profile)?;
        self.request(uid, enabled, source.clone(), source)
    }

    fn request(
        &mut self,
        uid: &str,
        enabled: bool,
        source: Option<String>,
        confirmation: Option<String>,
    ) -> Result<()> {
        ensure!(
            !enabled || source == confirmation,
            "Confirm the current profile DNS policy first"
        );
        let setting = ProfileDnsSettings::request(enabled, source, confirmation)
            .map_err(|_| anyhow::anyhow!("Confirm the current profile DNS policy first"))?;
        self.settings.insert(
            uid.to_owned(),
            Entry {
                policy: setting,
                pinned: None,
            },
        );
        Ok(())
    }
}

impl DnsOverrides {
    pub fn new(home: &Path, legacy_enabled: bool) -> Self {
        Self {
            path: home.join("dns_overrides.yaml"),
            legacy_enabled,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub async fn load(&self) -> Result<DnsBatch> {
        let settings = if tokio::fs::try_exists(&self.path).await? {
            help::read_yaml(&self.path).await?
        } else {
            BTreeMap::new()
        };
        Ok(DnsBatch {
            legacy_enabled: self.legacy_enabled,
            settings,
        })
    }

    pub async fn save_batch(&self, original: &DnsBatch, updated: &DnsBatch) -> Result<()> {
        let _guard = DNS_WRITE.lock().await;
        ensure!(&self.load().await? == original, "DNS settings changed");
        if original != updated {
            help::save_yaml(&self.path, &updated.settings, None).await?;
        }
        Ok(())
    }

    pub async fn resolve(&self, uid: &str, config: &Mapping) -> Result<DnsOverride> {
        let _guard = DNS_WRITE.lock().await;
        let mut data = self.load().await?;
        let (state, change) = data.evaluate(uid, config)?;
        if let Some(setting) = change {
            data.settings.insert(
                uid.to_owned(),
                Entry {
                    policy: setting,
                    pinned: state.pinned.clone(),
                },
            );
            help::save_yaml(&self.path, &data.settings, None).await?;
        }
        Ok(state)
    }

    pub async fn set(
        &self,
        uid: &str,
        config: &Mapping,
        enabled: bool,
        confirmation: Option<&str>,
    ) -> Result<(DnsBatch, DnsBatch)> {
        let original = self.load().await?;
        let mut data = original.clone();
        data.request(
            uid,
            enabled,
            dns_override_source(uid, config)?,
            confirmation.map(str::to_owned),
        )?;
        self.save_batch(&original, &data).await?;
        Ok((original, data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn legacy_confirmation_is_read_only_until_explicitly_saved() -> Result<()> {
        let home = std::env::temp_dir().join(nanoid::nanoid!());
        tokio::fs::create_dir(&home).await?;
        let home = scopeguard::guard(home, |path| {
            let _ = std::fs::remove_dir_all(path);
        });
        let store = DnsOverrides::new(&home, false);
        let legacy = "A: {enabled: true, confirmation: B3nh3xe+HLaRdNl+aUejzpf/km+4ezND+XeEkTG+cjo=}";
        tokio::fs::write(store.path(), legacy).await?;
        let profile = serde_yaml_ng::from_str("dns: {proxy-server-nameserver: [1.1.1.1]}")?;
        let changed = serde_yaml_ng::from_str("dns: {proxy-server-nameserver: [9.9.9.9]}")?;
        let original = store.load().await?;
        assert!(original.enabled("A", &profile)?);
        assert!(!original.enabled("A", &changed)?);
        assert!(!original.enabled("B", &profile)?);
        assert!(store.resolve("A", &profile).await?.enabled);
        assert_eq!(tokio::fs::read_to_string(store.path()).await?, legacy);
        let mut approved = original.clone();
        approved.set_enabled("A", &profile, true)?;
        store.save_batch(&original, &approved).await?;
        assert_ne!(tokio::fs::read_to_string(store.path()).await?, legacy);
        assert!(store.resolve("A", &profile).await?.enabled);
        Ok(())
    }

    #[tokio::test]
    async fn preview_leaves_first_use_unwritten_and_cannot_replace_a_later_edit() -> Result<()> {
        let home = std::env::temp_dir().join(nanoid::nanoid!());
        tokio::fs::create_dir(&home).await?;
        let home = scopeguard::guard(home, |path| {
            let _ = std::fs::remove_dir_all(path);
        });
        let store = DnsOverrides::new(&home, true);
        let original = store.load().await?;
        let plain = Mapping::new();
        assert!(original.enabled("A", &plain)?);
        assert!(!store.path().exists());
        let mut proposed = original.clone();
        proposed.set_enabled("A", &plain, true)?;
        store.set("B", &plain, false, None).await?;
        assert!(store.save_batch(&original, &proposed).await.is_err());
        assert!(!store.load().await?.may_be_enabled("B"));
        Ok(())
    }

    #[tokio::test]
    async fn profile_dns_override_requires_confirmation_and_survives_reopening() -> Result<()> {
        let home = std::env::temp_dir().join(nanoid::nanoid!());
        tokio::fs::create_dir(&home).await?;
        let home = scopeguard::guard(home, |path| {
            let _ = std::fs::remove_dir_all(path);
        });
        let config = serde_yaml_ng::from_str("dns: {proxy-server-nameserver: [1.1.1.1]}")?;
        let store = DnsOverrides::new(&home, false);
        let a = store.resolve("A", &config).await?;
        assert!(!a.enabled);
        assert_eq!(
            a.source.as_deref(),
            clash_verge_dns_policy::dns_override_source("A", &config)?.as_deref()
        );
        assert!(store.set("A", &config, true, None).await.is_err());
        store.set("A", &config, true, a.source.as_deref()).await?;

        let reopened = DnsOverrides::new(&home, false);
        assert!(reopened.resolve("A", &config).await?.enabled);
        assert!(!reopened.resolve("B", &config).await?.enabled);
        Ok(())
    }

    #[tokio::test]
    async fn profile_dns_override_invalidates_only_changed_policy_even_when_it_later_reverts() -> Result<()> {
        let home = std::env::temp_dir().join(nanoid::nanoid!());
        tokio::fs::create_dir(&home).await?;
        let home = scopeguard::guard(home, |path| {
            let _ = std::fs::remove_dir_all(path);
        });
        let store = DnsOverrides::new(&home, false);
        let empty = serde_yaml_ng::from_str(
            "dns: {proxy-server-nameserver: [], nameserver-policy: {}, proxy-server-nameserver-policy: ' '}",
        )?;
        store.set("B", &empty, true, None).await?;
        for key in [
            "proxy-server-nameserver",
            "proxy-server-nameserver-policy",
            "nameserver-policy",
        ] {
            let policy = if key == "proxy-server-nameserver" {
                "[1.1.1.1]"
            } else {
                "{a.example: 1.1.1.1, b.example: 2.2.2.2}"
            };
            let original = serde_yaml_ng::from_str(&format!("dns: {{{key}: {policy}}}"))?;
            store.set("A", &empty, true, None).await?;
            let changed = store.resolve("A", &original).await?;
            assert!(!changed.enabled && changed.invalidated);
            assert!(!store.resolve("A", &empty).await?.enabled);
            let source = changed.source.as_deref();
            store.set("A", &original, true, source).await?;
            let reordered = policy.replace(
                "a.example: 1.1.1.1, b.example: 2.2.2.2",
                "b.example: 2.2.2.2, a.example: 1.1.1.1",
            );
            let nodes = serde_yaml_ng::from_str(&format!("proxies: [new]\ndns: {{{key}: {reordered}}}"))?;
            assert!(store.resolve("A", &nodes).await?.enabled);
            let new_policy =
                serde_yaml_ng::from_str(&format!("dns: {{{key}: {}}}", policy.replace("1.1.1.1", "9.9.9.9")))?;
            assert!(store.set("A", &new_policy, true, source).await.is_err());
            assert!(store.resolve("A", &new_policy).await?.invalidated);
            assert!(!store.resolve("A", &original).await?.enabled);
            assert!(store.resolve("B", &empty).await?.enabled);
        }
        Ok(())
    }

    #[tokio::test]
    async fn profile_dns_override_remembers_legacy_choice_across_settings_restore() -> Result<()> {
        let home = std::env::temp_dir().join(nanoid::nanoid!());
        tokio::fs::create_dir(&home).await?;
        let home = scopeguard::guard(home, |path| {
            let _ = std::fs::remove_dir_all(path);
        });
        let store = DnsOverrides::new(&home, true);
        let plain = Mapping::new();
        let protected = serde_yaml_ng::from_str("dns: {nameserver-policy: {a.example: 1.1.1.1}}")?;
        assert!(store.resolve("A", &plain).await?.enabled);
        assert!(store.resolve("B", &protected).await?.invalidated);
        let restored = DnsOverrides::new(&home, false);
        assert!(restored.resolve("A", &plain).await?.enabled);
        assert!(!restored.resolve("B", &plain).await?.enabled);
        Ok(())
    }
    #[tokio::test]
    async fn dns_override_rolls_back_pins_and_discards_them_on_policy_changes() -> Result<()> {
        let home = tempfile::tempdir()?;
        let store = DnsOverrides::new(home.path(), false);
        let profile = serde_yaml_ng::from_str("dns: {proxy-server-nameserver: [system]}")?;
        let shared = serde_yaml_ng::from_str("dns: {enable: true}")?;
        let empty = store.load().await?;
        let mut batch = empty.clone();
        batch.set_enabled("A", &profile, true)?;
        batch.pin("A", &profile, &shared)?;
        store.save_batch(&empty, &batch).await?;
        let state = store.resolve("A", &profile).await?;
        assert_eq!(serde_json::to_value(&state)?["pinned"], true);
        for enabled in [false, true] {
            let (before, after) = store.set("A", &profile, enabled, state.source.as_deref()).await?;
            assert!(store.resolve("A", &profile).await?.pinned.is_none());
            store.save_batch(&after, &before).await?;
            assert_eq!(store.resolve("A", &profile).await?.pinned.as_ref(), Some(&shared));
        }
        let updated = serde_yaml_ng::from_str("dns: {proxy-server-nameserver: [1.1.1.1]}")?;
        assert!(store.resolve("A", &updated).await?.invalidated);
        assert!(store.load().await?.snapshot("A").is_none());
        assert!(!store.resolve("A", &profile).await?.enabled);
        Ok(())
    }
}
