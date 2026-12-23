use crate::{
    cmd,
    config::{Config, PrfItem, PrfOption, profiles::profiles_update_item_safe},
    core::{CoreManager, handle, tray, validate::ValidationOutcome},
    utils::{
        help::mask_err,
        network::{ProxyType, SubscriptionTooLarge},
    },
};
use anyhow::{Context as _, Result, bail};
use clash_verge_logging::{Type, logging, logging_error};
use smartstring::alias::String;

/// Toggle proxy profile
pub async fn toggle_proxy_profile(profile_index: String) {
    logging_error!(
        Type::Config,
        cmd::patch_profiles_config_by_profile_index(profile_index).await
    );
}

/// Tell the profile which node this group is on now.
///
/// The core is already switched by the time this runs, so failing to record is not a reason to
/// report the switch as failed — but it is worth a log line, because what the profile holds is
/// what gets re-applied the next time a core starts.
async fn record_switched_node(group_name: &str, proxy_name: &str) {
    if let Err(error) = crate::config::profiles::record_selected_node(group_name, proxy_name).await {
        logging!(
            warn,
            Type::Tray,
            "切换代理成功但未能记录到配置: {} -> {}, 错误: {error:#}",
            group_name,
            proxy_name
        );
    }
}

pub async fn switch_proxy_node(group_name: &str, proxy_name: &str) {
    match handle::Handle::mihomo()
        .select_node_for_group(group_name, proxy_name)
        .await
    {
        Ok(_) => {
            logging!(info, Type::Tray, "切换代理成功: {} -> {}", group_name, proxy_name);
            record_switched_node(group_name, proxy_name).await;
            handle::Handle::refresh_proxy_config();
            let _ = tray::Tray::global().update_menu().await;
            return;
        }
        Err(err) => {
            logging!(
                error,
                Type::Tray,
                "切换代理失败: {} -> {}, 错误: {:?}",
                group_name,
                proxy_name,
                err
            );
        }
    }

    match handle::Handle::mihomo()
        .select_node_for_group(group_name, proxy_name)
        .await
    {
        Ok(_) => {
            logging!(info, Type::Tray, "代理切换回退成功: {} -> {}", group_name, proxy_name);
            record_switched_node(group_name, proxy_name).await;
            handle::Handle::refresh_proxy_config();
            let _ = tray::Tray::global().update_menu().await;
        }
        Err(err) => {
            logging!(
                error,
                Type::Tray,
                "代理切换最终失败: {} -> {}, 错误: {:?}",
                group_name,
                proxy_name,
                err
            );
        }
    }
}

/// Return whether a fallback route was used. Read the network outside the write lock.
pub(crate) async fn refresh_subscription(
    profiles: &clash_verge_draft::Draft<crate::config::IProfiles>,
    root: &std::path::Path,
    uid: &str,
    option: Option<&PrfOption>,
) -> Result<bool> {
    refresh_subscription_with(profiles, root, uid, option, async |url, request| {
        PrfItem::download(url, None, None, Some(request)).await
    })
    .await
}

pub(crate) async fn refresh_subscription_with(
    profiles: &clash_verge_draft::Draft<crate::config::IProfiles>,
    root: &std::path::Path,
    uid: &str,
    option: Option<&PrfOption>,
    mut download: impl AsyncFnMut(&str, &PrfOption) -> Result<PrfItem>,
) -> Result<bool> {
    let original = profiles.latest_arc().get_item(uid)?.clone();
    let url = original.url.as_deref().context("Missing subscription URL")?;
    let mut request = PrfOption::merge(original.option.as_ref(), option).unwrap_or_default();
    for route in [None, Some(ProxyType::Localhost), Some(ProxyType::System)] {
        if let Some(proxy) = route {
            request.self_proxy = Some(matches!(proxy, ProxyType::Localhost));
            request.with_proxy = Some(matches!(proxy, ProxyType::System));
        }
        match download(url, &request).await {
            Ok(item) => {
                profiles_update_item_safe(profiles, root, &original, item).await?;
                return Ok(route.is_some());
            }
            Err(err) if err.is::<SubscriptionTooLarge>() || matches!(route, Some(ProxyType::System)) => {
                return Err(err);
            }
            Err(err) => logging!(
                warn,
                Type::Config,
                "[订阅更新] {}，尝试其他代理",
                mask_err(&err.to_string())
            ),
        }
    }
    bail!("No route available")
}

pub async fn update_profile(uid: &String, option: Option<&PrfOption>, is_mannual_trigger: bool) -> Result<()> {
    let profiles = Config::profiles().await;
    let original = profiles.latest_arc();
    let item = original.get_item(uid)?;
    let is_remote = item.itype.as_deref() == Some("remote");
    let auto =
        item.download_failure.is_none() && item.option.as_ref().and_then(|o| o.allow_auto_update).unwrap_or(false);
    let profile_persisted = is_remote && (is_mannual_trigger || auto);
    if profile_persisted {
        let profile_name = item.name.clone().unwrap_or_else(|| uid.clone());
        match refresh_subscription(&profiles, &crate::utils::dirs::app_home_dir()?, uid, option).await {
            Ok(true) => handle::Handle::notice_message("update_with_clash_proxy", profile_name),
            Ok(false) => {}
            Err(err) => {
                let message = mask_err(&err.to_string());
                if is_mannual_trigger {
                    let event = if err.is::<SubscriptionTooLarge>() {
                        "update_failed"
                    } else {
                        "update_failed_even_with_clash"
                    };
                    handle::Handle::notice_message(event, format!("{profile_name} - {message}"));
                }
                bail!(message);
            }
        }
    }
    let is_current = profiles.latest_arc().current.as_ref() == Some(uid);
    if profile_persisted && is_current {
        // The active candidate was already applied transactionally with its manifest.
        crate::config::profiles::activate_selected_nodes();
        handle::Handle::refresh_clash();
    }
    let should_refresh = !profile_persisted && (is_current || is_mannual_trigger);

    if should_refresh {
        logging!(info, Type::Config, "[订阅更新] 更新内核配置");
        match CoreManager::global().update_config_with_force(is_mannual_trigger).await {
            Ok(outcome) if outcome.is_valid() => {
                logging!(info, Type::Config, "[订阅更新] 更新成功");
                handle::Handle::refresh_clash();
            }
            Ok(outcome @ (ValidationOutcome::Skipped { .. } | ValidationOutcome::Busy)) if !is_mannual_trigger => {
                logging!(info, Type::Config, "[订阅更新] 本次配置刷新已跳过: {}", outcome);
            }
            result => {
                let message = match result {
                    Ok(outcome) => outcome.to_string(),
                    Err(err) => err.to_string(),
                };
                let message = mask_err(&message);
                logging!(error, Type::Config, "[订阅更新] 更新失败: {}", message);
                handle::Handle::notice_message("update_failed", &message);
                bail!(message);
            }
        }
    }

    Ok(())
}

/// 增强配置
pub async fn enhance_profiles() -> Result<ValidationOutcome> {
    CoreManager::global().update_config_forced().await
}
