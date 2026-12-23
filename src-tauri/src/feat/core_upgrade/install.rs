use anyhow::{Context as _, Result};
use std::path::Path;

/// Publish only after retaining the running executable. The new file may
/// still require a separate administrator confirmation for the service.
pub async fn install<A, R>(
    target: &Path,
    staged: &Path,
    expected: &str,
    service: bool,
    approve: impl Fn() -> A,
    restart: impl Fn() -> R,
) -> Result<()>
where
    A: Future<Output = Result<()>> + Send,
    R: Future<Output = Result<String>> + Send,
{
    let rollback = staged.with_extension("rollback");
    let restorable = target.try_exists()?;
    if restorable {
        std::fs::hard_link(target, &rollback).context("could not retain a rollback copy of the current core")?;
    }
    if let Err(error) = publish(staged, target) {
        if target.exists() {
            let _ = std::fs::remove_file(&rollback);
        }
        return Err(error);
    }
    if service && let Err(error) = approve().await {
        if restorable {
            publish(&rollback, target).with_context(|| {
                format!("service refused the core ({error:#}); failed to restore the previous core")
            })?;
        }
        return Err(error).context("service refused the updated core");
    }
    let result = restart().await.and_then(|running| {
        anyhow::ensure!(running == expected, "running core is {running}, expected {expected}");
        Ok(())
    });
    if let Err(error) = result {
        if !restorable {
            return Err(error).context("no previous executable was available to restore");
        }
        publish(&rollback, target).with_context(|| {
            format!(
                "upgrade failed ({error:#}); previous executable retained at {}",
                rollback.display()
            )
        })?;
        if service {
            approve().await.with_context(|| {
                format!("upgrade failed ({error:#}); reinstall the service to restore the previous core")
            })?;
        }
        restart()
            .await
            .with_context(|| format!("upgrade failed ({error:#}); previous core restored but could not restart"))?;
        return Err(error).context("upgrade failed; restored previous core");
    }
    let _ = std::fs::remove_file(&rollback);
    #[cfg(windows)]
    let _ = std::fs::remove_file(target.with_extension("old"));
    Ok(())
}

#[cfg(not(windows))]
fn publish(staged: &Path, target: &Path) -> Result<()> {
    std::fs::rename(staged, target).with_context(|| format!("failed to publish the core to {}", target.display()))
}

#[cfg(windows)]
fn publish(staged: &Path, target: &Path) -> Result<()> {
    if std::fs::rename(staged, target).is_ok() {
        return Ok(());
    }

    // A running executable cannot be replaced on Windows, but it can be moved aside.
    let displaced = target.with_extension("old");
    let _ = std::fs::remove_file(&displaced);
    std::fs::rename(target, &displaced)
        .with_context(|| format!("failed to move the running core aside from {}", target.display()))?;

    if let Err(error) = std::fs::rename(staged, target) {
        return match std::fs::rename(&displaced, target) {
            Ok(()) => Err(error).with_context(|| format!("failed to publish the core to {}", target.display())),
            Err(restore) => Err(error).with_context(|| {
                format!(
                    "failed to publish the core to {} and to restore it from {}: {restore}",
                    target.display(),
                    displaced.display()
                )
            }),
        };
    }

    let _ = std::fs::remove_file(&displaced);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn service_refusal_keeps_the_previous_core_and_reports_failure() -> anyhow::Result<()> {
        let root = fixture("refused")?;
        let target = root.join("verge-mihomo");
        let staged = root.join("stage");
        std::fs::write(&target, "old")?;
        std::fs::write(&staged, "new")?;
        let result = install(
            &target,
            &staged,
            "new",
            true,
            || async { anyhow::bail!("cancelled") },
            || async { Ok("new".to_owned()) },
        )
        .await;
        assert!(result.is_err());
        assert_eq!(std::fs::read(&target)?, b"old");
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[tokio::test]
    async fn restart_failure_or_wrong_running_version_restores_both_copies() -> anyhow::Result<()> {
        for failure in ["restart", "mismatch"] {
            let root = fixture(failure)?;
            let target = root.join("verge-mihomo");
            let staged = root.join("stage");
            let approved = root.join("approved");
            std::fs::write(&target, "old")?;
            std::fs::write(&approved, "old")?;
            std::fs::write(&staged, "new")?;
            let result = install(
                &target,
                &staged,
                "new",
                true,
                || async {
                    std::fs::copy(&target, &approved)?;
                    Ok(())
                },
                || async {
                    let loaded = std::fs::read_to_string(&approved)?;
                    if loaded == "new" {
                        if failure == "restart" {
                            anyhow::bail!("unavailable");
                        }
                        return Ok("other".to_owned());
                    }
                    Ok(loaded)
                },
            )
            .await;
            assert!(result.is_err());
            assert_eq!(std::fs::read(&target)?, b"old");
            assert_eq!(std::fs::read(&approved)?, b"old");
            std::fs::remove_dir_all(root)?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn only_reports_success_with_the_expected_live_core_in_either_mode() -> anyhow::Result<()> {
        for service in [false, true] {
            let root = fixture(if service { "service" } else { "sidecar" })?;
            let target = root.join("verge-mihomo");
            let staged = root.join("stage");
            let approved = root.join("approved");
            std::fs::write(&target, "old")?;
            std::fs::write(&staged, "new")?;
            install(
                &target,
                &staged,
                "new",
                service,
                || async {
                    std::fs::copy(&target, &approved)?;
                    Ok(())
                },
                || async { Ok(std::fs::read_to_string(if service { &approved } else { &target })?) },
            )
            .await?;
            assert_eq!(std::fs::read(&target)?, b"new");
            assert_eq!(approved.exists(), service);
            std::fs::remove_dir_all(root)?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn replacement_failure_leaves_the_previous_executable_reachable() -> anyhow::Result<()> {
        let root = fixture("publish")?;
        let target = root.join("verge-mihomo");
        std::fs::write(&target, "old")?;
        let result = install(
            &target,
            &root.join("missing"),
            "new",
            false,
            || async { Ok(()) },
            || async { Ok("new".to_owned()) },
        )
        .await;
        assert!(result.is_err());
        assert_eq!(std::fs::read(&target)?, b"old");
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    fn fixture(case: &str) -> anyhow::Result<std::path::PathBuf> {
        let root = std::env::temp_dir().join(format!("cv-test-{case}-{}", std::process::id()));
        std::fs::create_dir(&root)?;
        Ok(root)
    }
}
