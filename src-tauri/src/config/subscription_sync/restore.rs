use super::{Content, Source, SubscriptionSnapshot, read_profiles};
use crate::{
    config::{DownloadFailure, IProfiles, PrfItem, PrfOption},
    utils::tmpl,
};
use anyhow::{Context as _, Result};
use smartstring::alias::String as Text;
use std::{fs, io::Write as _, path::Path};
use tempfile::NamedTempFile;

struct Staging {
    dir: std::path::PathBuf,
    current: Option<Text>,
    unchanged: bool,
    cached: std::collections::HashSet<Text>,
    files: Vec<NamedTempFile>,
    items: Vec<PrfItem>,
}

impl Staging {
    fn write(&mut self, prefix: &str, body: &str) -> Result<Text> {
        let mut file = tempfile::Builder::new()
            .prefix(prefix)
            .rand_bytes(16)
            .suffix(if prefix == "s" { ".js" } else { ".yaml" })
            .tempfile_in(&self.dir)?;
        file.write_all(body.as_bytes())?;
        file.as_file().sync_all()?;
        let name = file
            .path()
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid profile name")?
            .into();
        self.files.push(file);
        Ok(name)
    }

    fn extension(&mut self, kind: &str, body: Option<&str>, global: Option<&str>) -> Result<Option<Text>> {
        let Some(body) = body else { return Ok(None) };
        let file = self.write(&kind[..1], body)?;
        let uid: Text = global
            .unwrap_or_else(|| file.split('.').next().unwrap_or_default())
            .into();
        self.items.push(PrfItem {
            uid: Some(uid.clone()),
            itype: Some(kind.into()),
            file: Some(file),
            ..Default::default()
        });
        Ok(Some(uid))
    }

    fn profile(&mut self, uid: &str, content: &Content, existing: Option<&PrfItem>) -> Result<()> {
        let mut option = PrfOption {
            merge: self.extension("merge", content.merge.as_deref(), None)?,
            script: self.extension("script", content.script.as_deref(), None)?,
            rules: self.extension("rules", content.rules.as_deref(), None)?,
            proxies: self.extension("proxies", content.proxies.as_deref(), None)?,
            groups: self.extension("groups", content.groups.as_deref(), None)?,
            ..Default::default()
        };
        let mut item = PrfItem {
            uid: Some(uid.into()),
            name: content.name.as_deref().map(Into::into),
            desc: content.desc.as_deref().map(Into::into),
            selected: existing.and_then(|i| i.selected.clone()),
            ..Default::default()
        };
        match &content.source {
            Source::Local(text) => {
                item.itype = Some("local".into());
                item.file = Some(self.write("L", text)?);
            }
            Source::Remote {
                url,
                user_agent,
                with_proxy,
                self_proxy,
                timeout_seconds,
                danger_accept_invalid_certs,
            } => {
                item.itype = Some("remote".into());
                item.url = Some(url.as_str().into());
                item.file = existing
                    .and_then(|i| i.file.clone())
                    .or_else(|| Some(format!("R{}.yaml", nanoid::nanoid!(16)).into()));
                item.extra = existing.and_then(|i| i.extra);
                item.updated = existing.and_then(|i| i.updated);
                item.home = existing.and_then(|i| i.home.clone());
                if let Some(previous) = existing.filter(|i| i.url == item.url) {
                    item.download_failure = previous.download_failure;
                    // A cloud edit to the manifest must not refresh a locally edited source.
                    if let Some(file) = previous.file.as_deref()
                        && self
                            .dir
                            .join(file)
                            .symlink_metadata()
                            .is_ok_and(|meta| meta.is_file() && meta.len() > 0)
                    {
                        self.cached.insert(uid.into());
                    }
                }
                option.allow_auto_update = Some(false);
                option.user_agent = user_agent.as_deref().map(Into::into);
                option.with_proxy = *with_proxy;
                option.self_proxy = *self_proxy;
                option.timeout_seconds = *timeout_seconds;
                option.danger_accept_invalid_certs = *danger_accept_invalid_certs;
            }
        }
        item.option = Some(option);
        self.items.push(item);
        Ok(())
    }
}

impl SubscriptionSnapshot {
    /// The caller holds PROFILE_WRITE_LOCK until it installs the returned profiles in the draft.
    pub(crate) async fn restore_with_downloads(&self, root: &Path) -> Result<IProfiles> {
        let snapshot = self.clone();
        let root = root.to_owned();
        let mut stage = tokio::task::spawn_blocking(move || snapshot.prepare(&root)).await??;
        if !stage.unchanged {
            let mut items = std::mem::take(&mut stage.items);
            for item in &mut items {
                let Some(url) = item.url.as_deref() else { continue };
                // A previous failed download waits for an explicit manual refresh.
                if item.download_failure.is_some() || item.uid.as_ref().is_some_and(|id| stage.cached.contains(id)) {
                    continue;
                }
                match PrfItem::download(url, None, None, item.option.as_ref()).await {
                    Ok(download) => {
                        let body = download.file_data.context("Missing subscription body")?;
                        let (next, file) = tokio::task::spawn_blocking(move || {
                            let file = stage.write("R", &body)?;
                            Ok::<_, anyhow::Error>((stage, file))
                        })
                        .await??;
                        stage = next;
                        item.file = Some(file);
                        item.updated = download.updated;
                        item.home = download.home;
                        item.extra = download.extra;
                    }
                    Err(err) => {
                        item.download_failure = Some(if err.is::<crate::utils::network::SubscriptionTooLarge>() {
                            DownloadFailure::TooLarge
                        } else {
                            DownloadFailure::Unavailable
                        });
                    }
                }
            }
            stage.items = items;
        }
        tokio::task::spawn_blocking(move || stage.commit()).await?
    }

    #[cfg(test)]
    pub(crate) fn restore(&self, root: &Path) -> Result<IProfiles> {
        self.prepare(root)?.commit()
    }

    fn prepare(&self, root: &Path) -> Result<Staging> {
        let old = read_profiles(root)?;
        let items = old.items.context("Subscription list unavailable")?;
        let mut stage = Staging {
            dir: root.join("profiles"),
            current: old.current,
            unchanged: Self::capture(root)?.fingerprint()? == self.fingerprint()?,
            items: Vec::new(),
            files: Vec::new(),
            cached: Default::default(),
        };
        if stage.unchanged {
            stage.items = items;
            return Ok(stage);
        }
        stage.extension(
            "merge",
            Some(self.merge.as_deref().unwrap_or(tmpl::ITEM_MERGE)),
            Some("Merge"),
        )?;
        stage.extension(
            "script",
            Some(self.script.as_deref().unwrap_or(tmpl::ITEM_SCRIPT)),
            Some("Script"),
        )?;
        let reserved: std::collections::HashSet<_> = self.subscriptions.iter().map(|s| s.uid.as_str()).collect();
        let mut restored = std::collections::HashSet::new();
        for entry in &self.subscriptions {
            let kind = match entry.content.source {
                Source::Local(_) => "local",
                Source::Remote { .. } => "remote",
            };
            // Independent imports have different generated IDs. Reuse an unambiguous local
            // match without taking an ID reserved for another incoming subscription.
            let existing = items
                .iter()
                .find(|p| p.uid.as_deref() == Some(&entry.uid) && p.itype.as_deref() == Some(kind))
                .or_else(|| {
                    let mut matches = items.iter().filter(|p| {
                        p.itype.as_deref() == Some(kind)
                            && p.uid
                                .as_deref()
                                .is_some_and(|id| !reserved.contains(id) && !restored.contains(id))
                            && match &entry.content.source {
                                Source::Remote { url, .. } => p.url.as_deref() == Some(url),
                                Source::Local(_) => p.name.as_deref() == entry.content.name.as_deref(),
                            }
                    });
                    let candidate = matches.next()?;
                    matches.next().is_none().then_some(candidate)
                });
            let uid = existing.and_then(|i| i.uid.as_deref()).unwrap_or(&entry.uid);
            stage.profile(uid, &entry.content, existing)?;
            restored.insert(uid);
        }
        Ok(stage)
    }
}

impl Staging {
    fn commit(self) -> Result<IProfiles> {
        if self.unchanged {
            return Ok(IProfiles {
                current: self.current,
                items: Some(self.items),
            });
        }
        let root = self.dir.parent().context("Missing app directory")?;
        let mut usable = self
            .items
            .iter()
            .filter(|i| {
                matches!(i.itype.as_deref(), Some("local" | "remote"))
                    && i.file.as_deref().is_some_and(|name| self.dir.join(name).is_file())
            })
            .filter_map(|i| i.uid.as_ref());
        let current = self
            .current
            .filter(|id| usable.clone().any(|uid| uid == id))
            .or_else(|| usable.next().cloned());
        let profiles = IProfiles {
            current,
            items: Some(self.items),
        };
        let mut manifest = NamedTempFile::new_in(root)?;
        serde_yaml_ng::to_writer(&mut manifest, &profiles)?;
        manifest.as_file().sync_all()?;
        let mut created = scopeguard::guard(Vec::new(), |paths: Vec<std::path::PathBuf>| {
            for file in paths {
                let _ = fs::remove_file(file);
            }
        });
        for file in self.files {
            let (_, path) = file.keep()?;
            created.push(path);
        }
        manifest.persist(root.join("profiles.yaml"))?;
        scopeguard::ScopeGuard::into_inner(created);
        Ok(profiles)
    }
}
