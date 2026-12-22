use crate::core::backup::{
    Storage,
    archive::{self, BackupScope},
};
use crate::{
    config::{Config, IClashTemp, IProfiles, IVerge},
    core::{CoreManager, backup, proxy_control, proxy_control::SystemProxyStateUnknown},
    process::AsyncHandler,
    utils::{
        dirs::{PathBufExec as _, app_home_dir, local_backup_dir, verge_path},
        help,
    },
};
use anyhow::{Result, anyhow};
use chrono::Utc;
use clash_verge_logging::{Type, logging};
use reqwest_dav::list_cmd::ListFile;
use serde::Serialize;
use smartstring::alias::String;
use std::path::PathBuf;
use tokio::fs;

#[derive(Debug, Serialize)]
pub struct LocalBackupFile {
    pub filename: String,
    pub path: String,
    pub last_modified: String,
    pub content_length: u64,
    pub scope: Option<BackupScope>,
}

/// Reloads restored configs into memory while preserving WebDAV credentials.
async fn finalize_restored_verge_config(restore_profiles: bool) -> Result<()> {
    let restored = help::read_yaml::<IVerge>(&verge_path()?).await?;

    let restored_clash = IClashTemp::new().await;
    let clash_draft = Config::clash().await;
    clash_draft.edit_draft(|d| {
        *d = restored_clash.clone();
    });
    clash_draft.apply();

    if restore_profiles {
        let restored_profiles = IProfiles::new().await;
        let profiles_draft = Config::profiles().await;
        profiles_draft.edit_draft(|d| {
            *d = restored_profiles.clone();
        });
        profiles_draft.apply();
    }

    let verge_draft = Config::verge().await;
    {
        // Hold the write lock so a concurrent patch cannot stage a draft the proxy write reads.
        let _config_write = Config::lock_config_write().await;
        verge_draft.edit_draft(|d| {
            *d = restored.clone();
        });
        verge_draft.apply();

        // Turn it off here; a failing core side effect below would otherwise skip this step.
        if !restored.enable_system_proxy.unwrap_or_default() {
            let result = async {
                let _lifecycle = CoreManager::global().lifecycle_lock.lock().await;
                proxy_control::apply().await?;
                proxy_control::refresh_guard().await
            }
            .await;
            if let Err(err) = result {
                logging!(error, Type::Backup, "Failed to turn the system proxy off: {err:#?}");
                if SystemProxyStateUnknown::is_in(&err) {
                    return Err(err);
                }
            }
        }
    }

    // Run configuration side effects without rewriting the already-restored file.
    if let Err(err) = super::patch_verge(&restored, true).await {
        logging!(error, Type::Backup, "Failed to apply restored verge config: {err:#?}");
        // Propagate unknown proxy state; ordinary side-effect failures stay logged.
        if SystemProxyStateUnknown::is_in(&err) {
            return Err(err);
        }
    }
    Ok(())
}

pub async fn list_wevdav_backup() -> Result<Vec<ListFile>> {
    backup::WebDavClient::global().list().await.map_err(|err| {
        logging!(error, Type::Backup, "Failed to list WebDAV backup files: {err:#?}");
        err
    })
}

pub async fn delete_webdav_backup(filename: String) -> Result<()> {
    backup::validate_filename(&filename)?;
    anyhow::ensure!(!filename.contains(['%', '?', '#']), "Invalid WebDAV filename");
    backup::WebDavClient::global().delete(filename).await.map_err(|err| {
        logging!(error, Type::Backup, "Failed to delete WebDAV backup file: {err:#?}");
        err
    })
}

fn storage(webdav: bool) -> Result<Storage<'static>> {
    if webdav {
        Ok(Storage::WebDav(backup::WebDavClient::global()))
    } else {
        Ok(Storage::Local(local_backup_dir()?))
    }
}

pub async fn preview_backup(filename: String, webdav: bool) -> Result<BackupScope> {
    let bytes = storage(webdav)?.read(&filename).await?;
    archive::preview(&app_home_dir()?, &bytes)
}

pub async fn create_manual_backup(webdav: bool) -> Result<()> {
    let (name, bytes) = {
        let _backup = backup::BACKUP_LOCK.lock().await;
        let _profile = crate::config::profiles::PROFILE_WRITE_LOCK.lock().await;
        let _config = Config::lock_config_write().await;
        let home = app_home_dir()?;
        let bytes = AsyncHandler::spawn_blocking(move || archive::create(&home)).await??;
        let kind = if archive::preview(&app_home_dir()?, &bytes)?.includes_profiles {
            "full"
        } else {
            "settings"
        };
        let now = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S-%f");
        (format!("{}-backup-{now}-{kind}.zip", std::env::consts::OS), bytes)
    };
    storage(webdav)?.write(&name, bytes).await
}

pub async fn restore_manual_backup(filename: String, webdav: bool, expected: BackupScope) -> Result<()> {
    let bytes = storage(webdav)?.read(&filename).await?;
    let _backup = backup::BACKUP_LOCK.lock().await;
    let _profile = crate::config::profiles::PROFILE_WRITE_LOCK.lock().await;
    let snapshots = {
        let _config = Config::lock_config_write().await;
        archive::restore(&app_home_dir()?, &bytes, expected).await?
    };
    if let Err(error) = finalize_restored_verge_config(expected.restores_profiles).await {
        crate::config::snapshot::restore_files(&snapshots).await?;
        if let Err(rollback) = finalize_restored_verge_config(expected.restores_profiles).await {
            logging!(error, Type::Backup, "Failed to reapply local settings: {rollback:#}");
        }
        return Err(error);
    }
    Ok(())
}

pub async fn import_local_backup(source: String) -> Result<String> {
    let source_path = PathBuf::from(source.as_str());
    if !source_path.exists() {
        return Err(anyhow!("Backup file not found: {source}"));
    }
    if !source_path.is_file() {
        return Err(anyhow!("Backup path is not a file: {source}"));
    }

    let ext = source_path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_default();
    if ext != "zip" {
        return Err(anyhow!("Only .zip backup files are supported"));
    }

    let file_name = source_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow!("Invalid backup file name"))?;

    let backup_dir = local_backup_dir()?;
    backup::validate_filename(file_name)?;
    let target_path = backup_dir.join(file_name);

    if target_path == source_path {
        return Ok(file_name.to_string().into());
    }

    if let Some(parent) = target_path.parent() {
        fs::create_dir_all(parent).await?;
    }

    if target_path.exists() {
        return Err(anyhow!("Backup file already exists: {file_name}"));
    }

    fs::copy(&source_path, &target_path)
        .await
        .map_err(|err| anyhow!("Failed to import backup file: {err:#?}"))?;

    Ok(file_name.to_string().into())
}

pub async fn list_local_backup() -> Result<Vec<LocalBackupFile>> {
    let backup_dir = local_backup_dir()?;
    if !backup_dir.exists() {
        return Ok(vec![]);
    }

    let mut backups = Vec::new();
    let mut dir = fs::read_dir(&backup_dir).await?;
    while let Some(entry) = dir.next_entry().await? {
        let path = entry.path();
        let metadata = entry.metadata().await?;
        if !metadata.is_file() {
            continue;
        }

        let file_name = match path.file_name().and_then(|name| name.to_str()) {
            Some(name) => name,
            None => continue,
        };
        let last_modified = metadata
            .modified()
            .map(|time| chrono::DateTime::<Utc>::from(time).to_rfc3339())
            .unwrap_or_default();
        if backup::validate_filename(file_name).is_err() {
            continue;
        }
        let scope = std::fs::File::open(&path)
            .ok()
            .and_then(|file| archive::inspect(backup_dir.parent()?, file).ok());
        backups.push(LocalBackupFile {
            scope,
            filename: file_name.into(),
            path: path.to_string_lossy().into(),
            last_modified: last_modified.into(),
            content_length: metadata.len(),
        });
    }

    backups.sort_by(|a, b| b.filename.cmp(&a.filename));
    Ok(backups)
}

pub async fn delete_local_backup(filename: String) -> Result<()> {
    let backup_dir = local_backup_dir()?;
    backup::validate_filename(&filename)?;
    let target_path = backup_dir.join(filename.as_str());
    if !target_path.exists() {
        logging!(warn, Type::Backup, "Local backup file not found: {}", filename);
        return Ok(());
    }
    target_path.remove_if_exists().await?;
    Ok(())
}

pub async fn export_local_backup(filename: String, destination: String) -> Result<()> {
    let backup_dir = local_backup_dir()?;
    backup::validate_filename(&filename)?;
    let source_path = backup_dir.join(filename.as_str());
    anyhow::ensure!(source_path.symlink_metadata()?.is_file(), "Invalid backup path");
    let dest_path = PathBuf::from(destination.as_str());
    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent).await?;
    }

    fs::copy(&source_path, &dest_path)
        .await
        .map(|_| ())
        .map_err(|err| anyhow!("Failed to export backup file: {err:#?}"))?;
    Ok(())
}
