use super::{CmdResult, CommandFailure, WithErrorCode as _, proxy_aware_coded_error, proxy_aware_error};
use crate::feat;
use crate::utils::{dirs, yaml_emitter};
use crate::{
    cmd::StringifyErr as _,
    config::{
        ClashInfo, Config,
        dns::{DnsOverride, DnsOverrides},
        profiles::{PROFILE_WRITE_LOCK, profiles_save_file_safe},
    },
    constants,
    core::{
        CoreManager, handle,
        validate::{CoreConfigValidator, ValidationOutcome},
    },
};
use clash_verge_logging::{Type, logging, logging_error};
use compact_str::CompactString;
use serde_yaml_ng::Mapping;
use smartstring::alias::String;
use tokio::fs;

#[tauri::command]
pub async fn copy_clash_env() -> CmdResult {
    feat::copy_clash_env().await;
    Ok(())
}

#[tauri::command]
pub async fn get_clash_info() -> CmdResult<ClashInfo> {
    Ok(Config::clash().await.data_arc().get_client_info())
}

#[tauri::command]
pub async fn patch_clash_config(payload: Mapping) -> CmdResult {
    let _guard = Config::lock_config_write().await;
    feat::patch_clash(&payload)
        .await
        .map_err(|error| proxy_aware_coded_error(&error, "CLASH_CONFIG_UPDATE_FAILED"))
}

#[tauri::command]
pub async fn patch_clash_mode(payload: String) -> CmdResult {
    feat::change_clash_mode(payload)
        .await
        .with_error_code("CLASH_MODE_UPDATE_FAILED")
}

/// Reads the saved mode without depending on strict mihomo `/configs` deserialization.
#[tauri::command]
pub async fn get_clash_mode() -> CmdResult<Option<String>> {
    Ok(Config::clash().await.data_arc().get_mode().map(Into::into))
}

#[tauri::command]
pub async fn start_core() -> CmdResult {
    let result = CoreManager::global()
        .start_core()
        .await
        .map_err(|error| proxy_aware_coded_error(&error, "CORE_START_FAILED"));
    if result.is_ok() {
        handle::Handle::refresh_clash();
    }
    result
}

#[tauri::command]
pub async fn stop_core() -> CmdResult {
    logging_error!(Type::Core, profiles_save_file_safe().await);
    let result = CoreManager::global()
        .stop_core()
        .await
        .map_err(|error| proxy_aware_coded_error(&error, "CORE_STOP_FAILED"));
    if result.is_ok() {
        handle::Handle::refresh_clash();
    }
    result
}

#[tauri::command]
pub async fn restart_core() -> CmdResult {
    logging_error!(Type::Core, profiles_save_file_safe().await);
    let result = CoreManager::global()
        .restart_core()
        .await
        .map_err(|error| proxy_aware_coded_error(&error, "CORE_RESTART_FAILED"));
    if result.is_ok() {
        handle::Handle::refresh_clash();
    }
    result
}

/// Replaces the managed core binary atomically instead of letting mihomo overwrite itself.
#[tauri::command]
pub async fn upgrade_clash_core(force: bool) -> CmdResult<feat::CoreUpgradeReport> {
    let report = feat::upgrade_core(force).await.with_error_code("CORE_UPGRADE_FAILED")?;
    if report.upgraded {
        handle::Handle::refresh_clash();
    }
    Ok(report)
}

#[tauri::command]
pub async fn test_delay(url: String) -> CmdResult<u32> {
    let result = match feat::test_delay(url).await {
        Ok(delay) => delay,
        Err(e) => {
            logging!(error, Type::Cmd, "{}", e);
            10000u32
        }
    };
    Ok(result)
}

#[tauri::command]
pub async fn save_dns_config(dns_config: Mapping) -> CmdResult {
    use crate::utils::dirs;
    use tokio::fs;

    let dns_path = dirs::app_home_dir().stringify_err()?.join(constants::files::DNS_CONFIG);

    let _guard = PROFILE_WRITE_LOCK.lock().await;
    let yaml_str = yaml_emitter::to_mihomo_config_string(&dns_config).stringify_err()?;
    fs::write(&dns_path, yaml_str).await.stringify_err()?;
    logging!(info, Type::Config, "DNS config saved to {dns_path:?}");

    Ok(())
}

#[tauri::command]
pub fn take_dns_override_notice() -> bool {
    crate::config::dns::take_notice()
}

async fn current_dns_override() -> CmdResult<Option<(DnsOverrides, Mapping, DnsOverride)>> {
    let profiles = Config::profiles().await.data_arc();
    let Some(uid) = profiles.current.as_deref() else {
        return Ok(None);
    };
    let config = profiles.current_mapping().await.stringify_err()?;
    let legacy = Config::verge().await.data_arc().enable_dns_settings.unwrap_or(false);
    let store = DnsOverrides::new(&dirs::app_home_dir().stringify_err()?, legacy);
    let state = store.resolve(uid, &config).await.stringify_err()?;
    state.notify_if_disabled();
    Ok(Some((store, config, state)))
}

#[tauri::command]
pub async fn get_dns_override() -> CmdResult<Option<DnsOverride>> {
    let _guard = PROFILE_WRITE_LOCK.lock().await;
    Ok(current_dns_override().await?.map(|(_, _, state)| state))
}

#[tauri::command]
pub async fn set_dns_override(uid: String, enabled: bool, confirmation: Option<String>) -> CmdResult {
    let _guard = PROFILE_WRITE_LOCK.lock().await;
    let Some((store, config, previous)) = current_dns_override().await? else {
        return Err("No active profile".into());
    };
    if previous.uid != uid.as_str() {
        return Err("Active profile changed".into());
    }
    if enabled {
        let dns_path = dirs::app_home_dir().stringify_err()?.join(constants::files::DNS_CONFIG);
        let yaml = fs::read_to_string(dns_path).await.stringify_err_log(|e| {
            logging!(error, Type::Config, "Failed to read DNS config: {e}");
        })?;
        serde_yaml_ng::from_str::<Mapping>(&yaml).stringify_err()?;
    }
    let (before, after) = store
        .set(&uid, &config, enabled, confirmation.as_deref())
        .await
        .stringify_err()?;
    if let Err(error) = CoreManager::global().update_config_checked().await {
        store.save_batch(&after, &before).await.stringify_err()?;
        return Err(proxy_aware_error(&error));
    }
    handle::Handle::refresh_clash();
    Ok(())
}

/// Editing the shared file never opts the current profile into an override.
#[tauri::command]
pub async fn apply_dns_config() -> CmdResult {
    let _guard = PROFILE_WRITE_LOCK.lock().await;
    if let Some((_, _, state)) = current_dns_override().await?
        && state.enabled
        && state.pinned.is_none()
    {
        CoreManager::global()
            .update_config_checked()
            .await
            .map_err(|error| proxy_aware_error(&error))?;
        handle::Handle::refresh_clash();
    }
    Ok(())
}

#[tauri::command]
pub async fn get_dns_config_content() -> CmdResult<Option<String>> {
    use crate::utils::dirs;
    use tokio::fs;

    let dns_path = dirs::app_home_dir().stringify_err()?.join(constants::files::DNS_CONFIG);

    match fs::read_to_string(&dns_path).await {
        Ok(content) => Ok(Some(content.into())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(CommandFailure::plain(error)),
    }
}

#[tauri::command]
pub async fn validate_dns_config() -> CmdResult<ValidationOutcome> {
    let app_dir = dirs::app_home_dir().stringify_err()?;
    let dns_path = app_dir.join(constants::files::DNS_CONFIG);
    let dns_path_str = dns_path.to_str().unwrap_or_default();

    if !dns_path.exists() {
        return Ok(ValidationOutcome::invalid_from_message("DNS config file not found"));
    }

    CoreConfigValidator::validate_config_file_outcome(dns_path_str, None)
        .await
        .stringify_err()
}

#[tauri::command]
pub async fn get_clash_logs() -> CmdResult<Vec<CompactString>> {
    let logs = CoreManager::global().get_clash_logs().await.unwrap_or_default();
    Ok(logs)
}
