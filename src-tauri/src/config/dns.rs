use crate::utils::help;
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::digest;
use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use tokio::sync::Mutex;

static DNS_WRITE: Mutex<()> = Mutex::const_new(());

#[derive(Default, Deserialize, Serialize)]
struct Setting {
    enabled: bool,
    confirmation: Option<String>,
}

#[derive(Serialize)]
pub struct DnsOverride {
    pub uid: String,
    pub enabled: bool,
    #[serde(skip)]
    pub invalidated: bool,
    pub source: Option<String>,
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

fn protected_source(uid: &str, config: &Mapping) -> Result<Option<String>> {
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

impl DnsOverrides {
    pub fn new(home: &Path, legacy_enabled: bool) -> Self {
        Self {
            path: home.join("dns_overrides.yaml"),
            legacy_enabled,
        }
    }

    async fn load(&self) -> Result<BTreeMap<String, Setting>> {
        if !tokio::fs::try_exists(&self.path).await? {
            return Ok(BTreeMap::new());
        }
        help::read_yaml(&self.path).await
    }

    pub async fn resolve(&self, uid: &str, config: &Mapping) -> Result<DnsOverride> {
        let source = protected_source(uid, config)?;
        let _guard = DNS_WRITE.lock().await;
        let mut data = self.load().await?;
        let first_use = !data.contains_key(uid);
        let setting = data.entry(uid.to_owned()).or_insert(Setting {
            enabled: self.legacy_enabled,
            confirmation: None,
        });
        let invalidated = setting.enabled && source.is_some() && setting.confirmation != source;
        let clear = setting.confirmation.is_some() && setting.confirmation != source;
        if invalidated || clear {
            setting.enabled &= !invalidated;
            setting.confirmation = None;
        }
        let enabled = setting.enabled;
        if first_use || invalidated || clear {
            help::save_yaml(&self.path, &data, None).await?;
        }
        Ok(DnsOverride {
            uid: uid.to_owned(),
            enabled,
            source,
            invalidated,
        })
    }

    pub async fn set(&self, uid: &str, config: &Mapping, enabled: bool, confirmation: Option<&str>) -> Result<()> {
        let source = protected_source(uid, config)?;
        ensure!(
            !enabled || confirmation == source.as_deref(),
            "Confirm the current profile DNS policy first"
        );
        let _guard = DNS_WRITE.lock().await;
        let mut data = self.load().await?;
        data.insert(
            uid.to_owned(),
            Setting {
                enabled,
                confirmation: source.filter(|_| enabled),
            },
        );
        help::save_yaml(&self.path, &data, None).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(a.source.is_some());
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
}
