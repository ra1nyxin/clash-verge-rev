//! In-app mihomo core upgrade.
//!
//! The core replaces itself by truncating its own running executable in place, which macOS
//! kills under Hardened Runtime and which leaves a 0-byte core behind when interrupted
//! (clash-verge-rev#6834). Verge downloads the release itself instead, stages a verified
//! copy beside the managed core and renames it into place: `rename` never touches the inode
//! the running core is executing from, so no page validation can fail.

use crate::{
    config::Config,
    core::{CoreManager, manager::RunningMode},
    utils::network::{NetworkManager, ProxyType},
};
use anyhow::{Context as _, Result, anyhow, bail};
use clash_verge_logging::{Type, logging};
use std::{
    env::current_exe,
    ffi::OsStr,
    fs::File,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

mod install;
mod release;
use release::StableRelease;

const RELEASE_VERSION_URL: &str = "https://api.github.com/repos/MetaCubeX/mihomo/releases/latest";
const VERSION_TIMEOUT_SECS: u64 = 20;
const PACKAGE_TIMEOUT_SECS: u64 = 300;
/// Well above any real core package, low enough that a wrong response cannot exhaust memory.
const MAX_PACKAGE_BYTES: usize = 64 * 1024 * 1024;

static STAGING_GENERATION: AtomicU64 = AtomicU64::new(0);
/// Serialize upgrades, including the prompt and any recovery.
static UPGRADE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug, serde::Serialize)]
pub struct CoreUpgradeReport {
    /// False when the managed core was already at the latest version.
    pub upgraded: bool,
    pub from: std::string::String,
    pub to: std::string::String,
}

pub async fn upgrade_core(force: bool) -> Result<CoreUpgradeReport> {
    let _serialized = UPGRADE_LOCK.lock().await;
    let core = Config::verge().await.latest_arc().get_valid_clash_core();
    let target = managed_core_path(&core)?;

    // Read the live process. A swapped sibling must never be executed just to discover its version.
    let installed = running_version().await.unwrap_or_default();

    let (proxy, release) = resolve_latest_version().await?;
    let latest = release.version.clone();
    logging!(
        info,
        Type::Core,
        "core upgrade: {core} installed={installed:?} latest={latest:?} via {proxy:?}"
    );

    if !force && installed == latest && target.is_file() {
        return Ok(CoreUpgradeReport {
            upgraded: false,
            from: installed,
            to: latest,
        });
    }

    let package = download_package(proxy, &release).await?;
    let staged = stage_core(&target, &package, &latest).map_err(|err| {
        if err
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
        {
            err.context("Cannot write the application directory. Update Clash Verge with an authorized installer")
        } else {
            err
        }
    })?;

    let manager = CoreManager::global();
    let service_mode = matches!(*manager.get_running_mode(), RunningMode::Service);
    if service_mode {
        // The rollback file might itself be re-approved. Reject drift before taking the backup.
        crate::core::service::SERVICE_MANAGER.confirm_ready().await?;
    }
    let service_installed =
        service_mode || tokio::task::spawn_blocking(crate::core::service::trusted_service_evidence).await??;
    anyhow::ensure!(
        manager.try_start_config_update(),
        "configuration update is already running"
    );
    scopeguard::defer! { manager.finish_config_update(); }
    install::install(
        &target,
        &staged.path,
        &latest,
        service_installed,
        || crate::core::service::stage_approved_core(&target),
        || async {
            if service_mode {
                crate::core::service::SERVICE_MANAGER.confirm_ready().await?;
            }
            manager
                .restart_core_during_config_update()
                .await
                .context("core replaced but failed to restart")?;
            if service_mode && !matches!(*manager.get_running_mode(), RunningMode::Service) {
                bail!("service mode was lost while restarting the core");
            }
            running_version().await
        },
    )
    .await?;

    logging!(info, Type::Core, "core upgrade: {core} now at {latest}");
    Ok(CoreUpgradeReport {
        upgraded: true,
        from: installed,
        to: latest,
    })
}

async fn running_version() -> Result<String> {
    let actual = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        crate::core::handle::Handle::mihomo().get_version(),
    )
    .await
    .context("timed out checking the running Mihomo version")??;
    Ok(actual.version)
}

/// The sidecar next to the app executable. On macOS development builds the Service runs a
/// staged copy of this file, so writing here is what makes an upgrade survive the next start.
fn managed_core_path(core: &str) -> Result<PathBuf> {
    let extension = if cfg!(windows) { ".exe" } else { "" };
    let path = current_exe()
        .context("failed to locate the current executable")?
        .with_file_name(format!("{core}{extension}"));
    Ok(path)
}

/// Mirrors the asset map in `scripts/prebuild.mjs` so an upgrade keeps the build variant
/// the bundled sidecar was taken from.
fn asset_base_name() -> Result<&'static str> {
    let arch = std::env::consts::ARCH;
    let unsupported = || anyhow!("no mihomo release asset for {}-{arch}", std::env::consts::OS);

    let name = if cfg!(target_os = "windows") {
        match arch {
            "x86_64" => "mihomo-windows-amd64-v2",
            "x86" => "mihomo-windows-386",
            "aarch64" => "mihomo-windows-arm64",
            _ => return Err(unsupported()),
        }
    } else if cfg!(target_os = "macos") {
        match arch {
            "x86_64" => "mihomo-darwin-amd64-v2-go122",
            "aarch64" => "mihomo-darwin-arm64-go122",
            _ => return Err(unsupported()),
        }
    } else {
        match arch {
            "x86_64" => "mihomo-linux-amd64-v2",
            "x86" => "mihomo-linux-386",
            "aarch64" => "mihomo-linux-arm64",
            "arm" => "mihomo-linux-armv7",
            "riscv64" => "mihomo-linux-riscv64",
            "loongarch64" => "mihomo-linux-loong64",
            _ => return Err(unsupported()),
        }
    };
    Ok(name)
}

/// Returns the proxy that reached GitHub so the package download reuses it.
async fn resolve_latest_version() -> Result<(ProxyType, StableRelease)> {
    let asset = asset_base_name()?;
    let extension = if cfg!(windows) { "zip" } else { "gz" };
    let mut last_error = None;
    for proxy in [ProxyType::Localhost, ProxyType::System, ProxyType::None] {
        let result = NetworkManager::new()
            .get_bytes(RELEASE_VERSION_URL, proxy, Some(VERSION_TIMEOUT_SECS), 2 * 1024 * 1024)
            .await
            .and_then(|data| StableRelease::parse(&serde_json::from_slice(&data)?, asset, extension));
        match result {
            Ok(release) => return Ok((proxy, release)),
            Err(error) => last_error = Some(error.context(format!("{proxy:?}: failed to resolve Mihomo Stable"))),
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow!("failed to read the latest core version")))
}

async fn download_package(proxy: ProxyType, release: &StableRelease) -> Result<Vec<u8>> {
    let bytes = NetworkManager::new()
        .get_bytes(&release.url, proxy, Some(PACKAGE_TIMEOUT_SECS), MAX_PACKAGE_BYTES)
        .await
        .with_context(|| format!("failed to download {}", release.url))?;
    release.verify(&bytes)?;
    Ok(bytes)
}

/// A staged core that is removed unless publishing renamed it away.
struct StagedCore {
    path: PathBuf,
}

impl Drop for StagedCore {
    fn drop(&mut self) {
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => logging!(
                warn,
                Type::Core,
                "core upgrade: failed to clean {}: {error}",
                self.path.display()
            ),
        }
    }
}

/// Unpacks, permits, signs and runs the new core before it is allowed anywhere near the
/// live path, so a bad download can never replace a working core.
fn stage_core(target: &Path, package: &[u8], version: &str) -> Result<StagedCore> {
    let directory = target
        .parent()
        .with_context(|| format!("the managed core has no parent directory: {}", target.display()))?;
    let core_name = target
        .file_name()
        .with_context(|| format!("the managed core has no file name: {}", target.display()))?;

    let (path, mut file) = create_staging_file(directory, core_name)?;
    let staged = StagedCore { path };

    unpack(package, &mut file).with_context(|| format!("failed to unpack the core package for {version}"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        let mut permissions = file
            .metadata()
            .with_context(|| format!("failed to inspect {}", staged.path.display()))?
            .permissions();
        permissions.set_mode(0o755);
        file.set_permissions(permissions)
            .with_context(|| format!("failed to make {} executable", staged.path.display()))?;
    }

    file.sync_all()
        .with_context(|| format!("failed to flush {}", staged.path.display()))?;
    drop(file);

    let staged_version = read_core_version(&staged.path).context("the staged core is not runnable")?;
    if staged_version != version {
        bail!("the staged core reports {staged_version}, expected {version}");
    }

    Ok(staged)
}

fn create_staging_file(directory: &Path, core_name: &OsStr) -> Result<(PathBuf, File)> {
    for _ in 0..32 {
        let generation = STAGING_GENERATION.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(
            ".{}.{}.{generation}.tmp",
            core_name.to_string_lossy(),
            std::process::id()
        ));

        match File::options().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(error).with_context(|| format!("failed to create {}", path.display()));
            }
        }
    }

    bail!("failed to create a unique staging file in {}", directory.display())
}

#[cfg(windows)]
fn unpack(package: &[u8], out: &mut File) -> Result<()> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(package)).context("invalid core archive")?;
    let mut entry = archive.by_index(0).context("the core archive is empty")?;
    std::io::copy(&mut entry, out).context("failed to extract the core")?;
    Ok(())
}

#[cfg(not(windows))]
fn unpack(package: &[u8], out: &mut File) -> Result<()> {
    let mut decoder = flate2::read::GzDecoder::new(package);
    std::io::copy(&mut decoder, out).context("failed to decompress the core")?;
    Ok(())
}

/// Keeps the `-v` probe and codesign from flashing a console window.
#[cfg(windows)]
fn new_command(program: impl AsRef<OsStr>) -> Command {
    use std::os::windows::process::CommandExt as _;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

#[cfg(not(windows))]
fn new_command(program: impl AsRef<OsStr>) -> Command {
    Command::new(program)
}

/// Parses the version out of `Mihomo Meta v1.19.30 darwin arm64 with go1.22.12 ...`.
fn read_core_version(path: &Path) -> Result<std::string::String> {
    let output = new_command(path)
        .arg("-v")
        .output()
        .with_context(|| format!("failed to run {} -v", path.display()))?;

    if !output.status.success() {
        bail!("{} -v exited with {}", path.display(), output.status);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .split_whitespace()
        .nth(2)
        .map(str::to_owned)
        .with_context(|| format!("unexpected version output from {}: {stdout}", path.display()))
}
