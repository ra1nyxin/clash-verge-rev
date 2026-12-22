//! The subscription page is independent of application settings and the runtime config.
//! Use from a blocking task under PROFILE_WRITE_LOCK when working on the live app directory.
use super::{IProfiles, PrfItem, PrfOption};
use crate::utils::tmpl;
use anyhow::{Context as _, Result, anyhow, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Subscription {
    uid: String,
    content: Content,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Content {
    name: Option<String>,
    desc: Option<String>,
    source: Source,
    merge: Option<String>,
    script: Option<String>,
    rules: Option<String>,
    proxies: Option<String>,
    groups: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Source {
    Local(String),
    Remote {
        url: String,
        user_agent: Option<String>,
        with_proxy: Option<bool>,
        self_proxy: Option<bool>,
        timeout_seconds: Option<u64>,
        danger_accept_invalid_certs: Option<bool>,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SubscriptionSnapshot {
    /// Expected Gist predecessor, authenticated but excluded from the portable fingerprint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) parent: Option<String>,
    version: u8,
    subscriptions: Vec<Subscription>,
    merge: Option<String>,
    script: Option<String>,
}

/// Local, one-shot restart marker. Never include it in either backup or sync data.
pub(crate) const RESTORE_RESTART: &str = ".restart-after-restore";

/// Treat unreadable or incomplete sync state as bound, independently of network and key availability.
pub(crate) fn profiles_allowed(home: &Path) -> bool {
    let sync = home.join("subscription-sync");
    match sync.symlink_metadata() {
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        Ok(meta) => meta.is_dir() && fs::read_dir(sync).is_ok_and(|mut entries| entries.next().is_none()),
    }
}

fn read_profiles(root: &Path) -> Result<IProfiles> {
    serde_yaml_ng::from_slice(&fs::read(root.join("profiles.yaml"))?).map_err(|_| anyhow!("Invalid subscription list"))
}

fn read_body(root: &Path, item: &PrfItem) -> Result<String> {
    let name = item.file.as_deref().context("Missing profile file name")?;
    let path = root.join("profiles").join(name);
    ensure!(path.symlink_metadata()?.is_file(), "Invalid profile file");
    Ok(fs::read_to_string(path)?)
}

fn valid_yaml(text: &str, allow_empty: bool) -> Result<()> {
    let value =
        serde_yaml_ng::from_str::<serde_yaml_ng::Value>(text).map_err(|_| anyhow!("Invalid subscription YAML"))?;
    ensure!(
        value.is_mapping() || allow_empty && value.is_null(),
        "Invalid subscription YAML"
    );
    Ok(())
}

impl SubscriptionSnapshot {
    fn validate(&self) -> Result<()> {
        ensure!(self.version == 1, "Unsupported subscription snapshot");
        let mut ids = HashSet::new();
        if let Some(text) = &self.merge {
            valid_yaml(text, true)?;
        }
        for entry in &self.subscriptions {
            let id = &entry.uid;
            ensure!(
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    && !matches!(id.as_str(), "Merge" | "Script")
                    && ids.insert(id),
                "Invalid subscription ID"
            );
            let content = &entry.content;
            match &content.source {
                Source::Local(text) => valid_yaml(text, false)?,
                Source::Remote { url, .. } => {
                    ensure!(
                        reqwest::Url::parse(url)
                            .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some()),
                        "Invalid subscription URL"
                    );
                }
            }
            for text in [&content.merge, &content.rules, &content.proxies, &content.groups]
                .into_iter()
                .flatten()
            {
                valid_yaml(text, true)?;
            }
        }
        Ok(())
    }

    pub(crate) fn capture(root: &Path) -> Result<Self> {
        let profiles = read_profiles(root)?;
        let items = profiles.items.context("Unavailable subscription list")?;
        let mut index = HashMap::new();
        let mut files = HashSet::new();
        for item in &items {
            let file = item.file.as_deref().context("Missing file name")?;
            ensure!(
                !file.contains(['/', '\\', ':']) && !file.is_empty() && !file.ends_with(['.', ' ']),
                "Invalid profile file name"
            );
            ensure!(files.insert(file.to_ascii_lowercase()), "Duplicate subscription file");
            let uid = item.uid.as_deref().context("Missing subscription ID")?;
            ensure!(index.insert(uid, item).is_none(), "Duplicate subscription ID");
        }
        let extension = |uid: Option<&str>, kind: &str| -> Result<Option<String>> {
            uid.map(|id| {
                let item = *index.get(id).context("Missing extension")?;
                ensure!(item.itype.as_deref() == Some(kind), "Wrong extension type");
                read_body(root, item)
            })
            .transpose()
        };
        let global = |id: &str, kind: &str, template: &str| -> Result<_> {
            Ok(extension(Some(id), kind)?.filter(|text| text.replace("\r\n", "\n") != template))
        };
        let mut subscriptions = Vec::new();
        for item in &items {
            let defaults = PrfOption::default();
            let opt = item.option.as_ref().unwrap_or(&defaults);
            let source = match item.itype.as_deref() {
                Some("remote") => Source::Remote {
                    url: item.url.as_ref().context("Missing subscription URL")?.to_string(),
                    user_agent: opt.user_agent.as_ref().map(ToString::to_string),
                    with_proxy: opt.with_proxy,
                    self_proxy: opt.self_proxy,
                    timeout_seconds: opt.timeout_seconds,
                    danger_accept_invalid_certs: opt.danger_accept_invalid_certs,
                },
                Some("local") => Source::Local(read_body(root, item)?),
                Some("merge" | "script" | "rules" | "groups" | "proxies") => continue,
                _ => anyhow::bail!("Invalid subscription type"),
            };
            subscriptions.push(Subscription {
                uid: item.uid.as_ref().context("Missing subscription ID")?.to_string(),
                content: Content {
                    name: item.name.as_ref().map(ToString::to_string),
                    desc: item.desc.as_ref().map(ToString::to_string),
                    source,
                    merge: extension(opt.merge.as_deref(), "merge")?,
                    script: extension(opt.script.as_deref(), "script")?,
                    rules: extension(opt.rules.as_deref(), "rules")?,
                    groups: extension(opt.groups.as_deref(), "groups")?,
                    proxies: extension(opt.proxies.as_deref(), "proxies")?,
                },
            });
        }
        let snapshot = Self {
            version: 1,
            parent: None,
            subscriptions,
            merge: global("Merge", "merge", tmpl::ITEM_MERGE)?,
            script: global("Script", "script", tmpl::ITEM_SCRIPT)?,
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    /// Generated IDs do not count as edits when two devices started with identical content.
    pub(crate) fn fingerprint(&self) -> Result<String> {
        let content: Vec<_> = self.subscriptions.iter().map(|s| &s.content).collect();
        let bytes = serde_json::to_vec(&(self.version, content, &self.merge, &self.script))?;
        Ok(STANDARD.encode(ring::digest::digest(&ring::digest::SHA256, &bytes)))
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.subscriptions.is_empty() && self.merge.is_none() && self.script.is_none()
    }
}

#[cfg(test)]
mod tests;

mod crypto;
mod restore;

pub(crate) use crypto::{SyncCredentials, store::CredentialStore};
