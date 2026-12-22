use crate::{
    config::{
        profiles::PROFILE_WRITE_LOCK,
        subscription_sync::{CredentialStore, SubscriptionSnapshot, SyncCredentials, profiles_allowed},
    },
    core::backup::BACKUP_LOCK,
};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write as _, path::PathBuf};

mod gist;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, State>;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum State {
    Synced,
    Partial,
    Choose,
    Conflict,
    Waiting,
    Unbound,
    Offline,
    Token,
    Missing,
    Incomplete,
    Storage,
    Decrypt,
    Local,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Action {
    #[serde(skip)]
    Changed,
    #[serde(skip)]
    Startup,
    Status,
    Sync,
    Unbind,
    Pull,
    Push,
    Bind {
        token: String,
        password: String,
        id: Option<String>,
    },
}

#[derive(Serialize, Clone)]
pub(crate) struct Status {
    state: State,
    bound: bool,
    choices: Vec<String>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Binding {
    format: Format,
    id: Option<String>,
    version: Option<String>,
    baseline: Option<String>,
    conflict: Option<Conflict>,
}

#[derive(Serialize, Deserialize, Default)]
enum Format {
    #[default]
    V1,
}

#[derive(Serialize, Deserialize)]
struct Conflict {
    local: String,
    version: String,
}

impl Binding {
    async fn target(
        &self,
        api: &gist::GitHub<'_>,
        id: Option<String>,
        choices: &mut Vec<String>,
    ) -> Result<Option<String>> {
        let target = match &self.id {
            Some(bound) => Some(bound.clone()),
            None => {
                let mut found = api.discover().await?;
                match id {
                    Some(id) if found.contains(&id) => Some(id),
                    Some(_) => return Err(State::Missing),
                    None if found.len() > 1 => {
                        *choices = found;
                        return Err(State::Choose);
                    }
                    None => found.pop(),
                }
            }
        };

        Ok(target)
    }
}

struct Sync {
    root: PathBuf,
    api: String,
    live: bool,
    last: tokio::sync::Mutex<Option<Status>>,
}

impl Sync {
    #[cfg(test)]
    fn isolated(root: &std::path::Path, api: &str) -> Self {
        Self {
            root: root.into(),
            api: api.into(),
            live: false,
            last: Default::default(),
        }
    }

    fn save(&self, binding: &Binding) -> Result<()> {
        let dir = self.root.join("subscription-sync");
        let mut tmp = tempfile::NamedTempFile::new_in(&dir).map_err(|_| State::Storage)?;
        tmp.write_all(&serde_json::to_vec(binding).map_err(|_| State::Storage)?)
            .map_err(|_| State::Storage)?;
        tmp.as_file().sync_all().map_err(|_| State::Storage)?;
        tmp.persist(dir.join("binding.json")).map_err(|_| State::Storage)?;
        Ok(())
    }

    async fn execute(&self, action: Action) -> Status {
        if matches!(action, Action::Status) {
            let previous = self.last.lock().await.clone();
            if let Some(last) = previous {
                return last;
            }
            let bound = !profiles_allowed(&self.root);
            return Status {
                state: if bound { State::Waiting } else { State::Unbound },
                choices: Vec::new(),
                bound,
            };
        }
        let _backup = BACKUP_LOCK.lock().await;
        let mut choices = Vec::new();
        let state = self.run(action, &mut choices).await.unwrap_or_else(|e| e);
        let result = Status {
            state,
            choices,
            bound: !profiles_allowed(&self.root),
        };
        *self.last.lock().await = Some(result.clone());
        result
    }

    fn load(&self) -> Result<Binding> {
        if profiles_allowed(&self.root) {
            return Ok(Binding::default());
        }
        let file = fs::read(self.root.join("subscription-sync/binding.json")).map_err(|_| State::Storage)?;
        let binding: Binding = serde_json::from_slice(&file).map_err(|_| State::Storage)?;
        if binding.id.is_none() && (binding.version.is_some() || binding.conflict.is_some()) {
            return Err(State::Storage);
        }
        Ok(binding)
    }

    async fn capture(&self) -> Result<(SubscriptionSnapshot, String)> {
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || {
            let local = SubscriptionSnapshot::capture(&root).map_err(|_| State::Local)?;
            let hash = local.fingerprint().map_err(|_| State::Local)?;
            Ok((local, hash))
        })
        .await
        .map_err(|_| State::Local)?
    }

    fn unbind(&self) -> Result<State> {
        CredentialStore::new(&self.root)
            .and_then(|s| s.clear())
            .map_err(|_| State::Storage)?;
        if let Err(e) = fs::remove_file(self.root.join("subscription-sync/binding.json"))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(State::Storage);
        }
        if !profiles_allowed(&self.root) {
            return Err(State::Storage);
        }
        Ok(State::Unbound)
    }

    fn consume_restore_restart(&self) -> Result<bool> {
        match fs::remove_file(self.root.join(crate::config::subscription_sync::RESTORE_RESTART)) {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(State::Storage),
        }
    }

    async fn run(&self, action: Action, choices: &mut Vec<String>) -> Result<State> {
        if matches!(action, Action::Unbind) {
            return self.unbind();
        }
        let after_restore = matches!(action, Action::Startup) && self.consume_restore_restart()?;
        let mut binding = self.load()?;
        if profiles_allowed(&self.root) && !matches!(action, Action::Bind { .. }) {
            return Ok(State::Unbound);
        }
        if after_restore {
            return Ok(if binding.conflict.is_some() {
                State::Conflict
            } else {
                State::Waiting
            });
        }
        let (local, hash) = {
            let _profile = PROFILE_WRITE_LOCK.lock().await;
            self.capture().await?
        };
        let base = binding.baseline.as_deref();
        let resolving = matches!(action, Action::Pull | Action::Push);
        let pull = matches!(action, Action::Pull);
        if matches!(action, Action::Changed) && base == Some(&hash) && binding.conflict.is_none() {
            return Ok(if binding.id.is_some() {
                State::Synced
            } else {
                State::Waiting
            });
        }
        let client = gist::client()?;
        let (credentials, cloud) = self.read_cloud(&mut binding, action, choices, &client).await?;
        let base = binding.baseline.as_deref();
        let api = gist::GitHub {
            client: &client,
            api: &self.api,
            token: credentials.token(),
        };
        let mut next = hash.clone();
        let mut state = State::Synced;
        let remote = match cloud {
            None if local.is_empty() => {
                binding.baseline = Some(hash);
                self.save(&binding)?;
                return Ok(State::Waiting);
            }
            None => {
                let cipher = credentials.seal(&local).map_err(|_| State::Local)?;
                if !api.discover().await?.is_empty() {
                    return Err(State::Incomplete);
                }
                api.create(&cipher).await?
            }
            Some((snapshot, remote)) => {
                let cloud_hash = snapshot.fingerprint().map_err(|_| State::Decrypt)?;
                if binding.version.as_deref() == Some(&remote.version) && base.is_some_and(|base| base != cloud_hash) {
                    return Err(State::Incomplete);
                }
                let confirm = resolving
                    && binding
                        .conflict
                        .as_ref()
                        .is_some_and(|pending| pending.local == hash && pending.version == remote.version);
                // Gist PATCH cannot compare-and-swap. A conflicting writer may have
                // verified success before this write. Protect that device on its next read too.
                let raced = snapshot.parent.is_some()
                    && snapshot.parent != remote.previous
                    && binding.version.as_ref() != Some(&remote.version);
                if raced && !confirm {
                    binding.conflict = Some(Conflict {
                        local: hash,
                        version: remote.version,
                    });
                    self.save(&binding)?;
                    return Ok(State::Conflict);
                }
                let automatic = !resolving && binding.conflict.is_none();
                if cloud_hash == hash {
                    remote
                } else if (confirm && pull) || (automatic && base.map_or_else(|| local.is_empty(), |base| base == hash))
                {
                    let _profile = PROFILE_WRITE_LOCK.lock().await;
                    if self.capture().await?.1 != hash {
                        return Err(State::Local);
                    }
                    state = self.restore(&snapshot).await?;
                    next = cloud_hash;
                    remote
                } else if (confirm && !pull)
                    || (automatic && base.map_or_else(|| snapshot.is_empty(), |base| base == cloud_hash))
                {
                    self.upload(&mut binding, &api, &credentials, remote, local, hash)
                        .await?
                } else {
                    binding.conflict = Some(Conflict {
                        local: hash,
                        version: remote.version,
                    });
                    self.save(&binding)?;
                    return Ok(State::Conflict);
                }
            }
        };
        self.save(&Binding {
            format: Format::V1,
            id: Some(remote.id),
            version: Some(remote.version),
            baseline: Some(next),
            conflict: None,
        })?;
        Ok(state)
    }

    async fn read_cloud(
        &self,
        binding: &mut Binding,
        action: Action,
        choices: &mut Vec<String>,
        client: &reqwest::Client,
    ) -> Result<(SyncCredentials, Option<(SubscriptionSnapshot, gist::Snapshot)>)> {
        let store = CredentialStore::new(&self.root).map_err(|_| State::Storage)?;
        let (token, password, id, stored) = match action {
            Action::Bind { token, password, id } => (token, Some(password), id, None),
            _ => {
                let stored = store.load().map_err(|_| State::Storage)?;
                (stored.token().to_owned(), None, None, Some(stored))
            }
        };
        let api = gist::GitHub {
            client,
            api: &self.api,
            token: &token,
        };
        let target = binding.target(&api, id, choices).await?;
        let remote = match target {
            Some(id) => Some(api.read(&id).await?),
            None => None,
        };
        let auth = password.is_some();
        let (credentials, cloud) = tokio::task::spawn_blocking(move || {
            let cipher = remote.as_ref().map(|r| r.body.as_str());
            let credentials = match stored {
                Some(stored) => stored,
                None => SyncCredentials::derive(&token, password.as_deref().ok_or(State::Token)?, cipher)
                    .map_err(|_| State::Decrypt)?,
            };
            let cloud = cipher
                .map(|s| credentials.open(s))
                .transpose()
                .map_err(|_| State::Decrypt)?;
            Ok((credentials, cloud.zip(remote)))
        })
        .await
        .map_err(|_| State::Local)??;
        if auth {
            store.save(&credentials).map_err(|_| State::Storage)?;
            binding.id = cloud.as_ref().map(|(_, remote)| remote.id.clone());
            self.save(binding)?;
        }
        Ok((credentials, cloud))
    }

    async fn upload(
        &self,
        binding: &mut Binding,
        api: &gist::GitHub<'_>,
        credentials: &SyncCredentials,
        remote: gist::Snapshot,
        mut local: SubscriptionSnapshot,
        hash: String,
    ) -> Result<gist::Snapshot> {
        local.parent = Some(remote.version.clone());
        let cipher = credentials.seal(&local).map_err(|_| State::Local)?;
        let head = api.read(&remote.id).await?;
        if head.version != remote.version || head.body != remote.body {
            credentials.open(&head.body).map_err(|_| State::Decrypt)?;
            binding.conflict = Some(Conflict {
                local: hash,
                version: head.version,
            });
            self.save(binding)?;
            return Err(State::Conflict);
        }
        let written = api.update(&head, &cipher).await?;
        if written.previous.as_ref() != Some(&head.version) {
            // Leave the old baseline intact. Both ciphertexts remain in Gist history.
            binding.conflict = Some(Conflict {
                local: hash,
                version: written.version,
            });
            self.save(binding)?;
            return Err(State::Conflict);
        }
        Ok(written)
    }

    async fn restore(&self, snapshot: &SubscriptionSnapshot) -> Result<State> {
        use crate::{
            config::{Config, profiles, snapshot as rollback},
            core::{CoreManager, handle::Handle, manager::RunningMode},
        };
        let previous = rollback::capture_files(&[self.root.join("profiles.yaml")])
            .await
            .map_err(|_| State::Local)?;
        let restored = snapshot
            .restore_with_downloads(&self.root)
            .await
            .map_err(|_| State::Local)?;
        let partial = restored
            .items
            .iter()
            .flatten()
            .any(|item| item.download_failure.is_some());
        if self.live {
            let draft = Config::profiles().await;
            let core = CoreManager::global();
            let refresh =
                *core.get_running_mode() != RunningMode::NotRunning && (!partial || restored.current.is_some());
            let guard = if refresh {
                match core
                    .update_config_forced_with_profiles(&restored, &draft.data_arc())
                    .await
                {
                    Ok(Ok(guard)) => Some(guard),
                    _ => {
                        rollback::restore_files(&previous).await.map_err(|_| State::Storage)?;
                        return Err(State::Local);
                    }
                }
            } else {
                None
            };
            draft.edit_draft(|d| *d = restored);
            draft.apply();
            drop(guard);
            Handle::refresh_profiles();
            if refresh {
                profiles::activate_selected_nodes();
                Handle::refresh_clash();
            }
        }
        Ok(if partial { State::Partial } else { State::Synced })
    }
}
pub(crate) async fn dispatch(action: Action) -> Status {
    use tauri::Emitter as _;
    static SERVICE: once_cell::sync::OnceCell<Sync> = once_cell::sync::OnceCell::new();
    let Ok(service) = SERVICE.get_or_try_init(|| {
        crate::utils::dirs::app_home_dir().map(|root| Sync {
            root,
            api: "https://api.github.com".to_owned(),
            live: true,
            last: Default::default(),
        })
    }) else {
        return Status {
            state: State::Storage,
            choices: Vec::new(),
            bound: true,
        };
    };
    let notify = !matches!(action, Action::Status);
    let status = service.execute(action).await;
    if notify && let Some(app) = crate::APP_HANDLE.get() {
        let _ = app.emit("subscription-sync", &status);
    }
    status
}

pub(crate) fn changed() {
    crate::process::AsyncHandler::spawn(|| async {
        dispatch(Action::Changed).await;
    });
}
