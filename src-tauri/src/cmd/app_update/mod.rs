use crate::utils::network::NetworkManager;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use clash_verge_i18n::t;
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use tauri_plugin_dialog::{DialogExt as _, MessageDialogButtons};

mod native;

#[cfg(test)]
mod tests;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Asset {
    signature: String,
    url: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    #[serde(with = "serde_with::rust::maps_duplicate_key_is_error")]
    platforms: BTreeMap<String, Asset>,
    repository: String,
    version: String,
    #[serde(rename = "manifestSignature", skip_serializing)]
    signature: String,
}

#[derive(Debug, PartialEq, Eq)]
enum Error {
    Channel,
    Manifest,
    Signature,
    Target,
    Download,
    Install,
    RollbackUnavailable,
    #[cfg(target_os = "linux")]
    Rollback,
    #[cfg(not(windows))]
    Restart,
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone)]
struct Channel {
    endpoint: String,
    key: PublicKey,
    current: Version,
    target: String,
    repository: String,
}

struct Update {
    version: String,
    asset: Asset,
    name: String,
    key: PublicKey,
}

fn decode(text: &str) -> Result<String> {
    String::from_utf8(STANDARD.decode(text).map_err(|_| Error::Signature)?).map_err(|_| Error::Signature)
}

enum Outcome {
    Latest,
    Cancelled,
    Ready(VerifiedPackage),
}

impl Channel {
    async fn prepare<F, C>(self, mut get: impl FnMut(String) -> F, confirm: impl FnOnce(String) -> C) -> Result<Outcome>
    where
        F: Future<Output = Result<reqwest::Response>>,
        C: Future<Output = bool>,
    {
        let rollback = self.target.starts_with("linux-").then(|| self.clone());
        let Some(update) = self
            .check(|url| {
                let response = get(url);
                async move {
                    let mut response = response.await?;
                    NetworkManager::read_bounded_body(&mut response, 128 * 1024)
                        .await
                        .map_err(|_| Error::Download)?
                        .ok_or(Error::Manifest)
                }
            })
            .await?
        else {
            return Ok(Outcome::Latest);
        };
        if !confirm(update.version.clone()).await {
            return Ok(Outcome::Cancelled);
        }
        let mut package = update.download(&mut get).await?;
        // A package manager can fail after removing files or the previous service.
        // Obtain a rollback only after confirmation, from the same immutable release channel.
        if let Some(installed) = rollback {
            let previous = installed.download_installed(get).await.map_err(|error| match error {
                Error::Download => Error::RollbackUnavailable,
                other => other,
            })?;
            package.rollback = Some(Box::new(previous));
        }
        Ok(Outcome::Ready(package))
    }

    async fn download_installed<F: Future<Output = Result<reqwest::Response>>>(
        self,
        mut get: impl FnMut(String) -> F,
    ) -> Result<VerifiedPackage> {
        let version = self.current.to_string();
        let name = filename(&self.target, &version)?;
        let url = format!(
            "https://github.com/{}/releases/download/autobuild-{version}/{name}",
            self.repository
        );
        let mut response = get(format!("{url}.sig")).await?;
        let bytes = NetworkManager::read_bounded_body(&mut response, 16 * 1024)
            .await
            .map_err(|_| Error::Download)?
            .ok_or(Error::Signature)?;
        let signature = std::str::from_utf8(&bytes)
            .map_err(|_| Error::Signature)?
            .trim()
            .to_owned();
        Update {
            version,
            asset: Asset { signature, url },
            name,
            key: self.key,
        }
        .download(get)
        .await
    }

    fn for_bundle(
        config: &Value,
        current: &str,
        arch: &str,
        bundle: Option<tauri::utils::config::BundleType>,
    ) -> Result<Self> {
        use tauri::utils::config::BundleType;
        let target = match bundle {
            Some(BundleType::Nsis) => format!("windows-{arch}-nsis"),
            Some(BundleType::App) => format!("darwin-{arch}-app"),
            Some(BundleType::Deb) => format!("linux-{arch}-deb"),
            Some(BundleType::Rpm) => format!("linux-{arch}-rpm"),
            _ => return Err(Error::Target),
        };
        filename(&target, current)?;
        Self::new(config, current, &target)
    }

    fn new(config: &Value, current: &str, target: &str) -> Result<Self> {
        let repository = config["autobuild"]["repository"].as_str().ok_or(Error::Channel)?;
        if !regex::Regex::new(r"^[a-zA-Z0-9-]+/[a-zA-Z0-9_][a-zA-Z0-9_.-]*$")
            .map_err(|_| Error::Channel)?
            .is_match(repository)
        {
            return Err(Error::Channel);
        }
        let endpoint =
            format!("https://raw.githubusercontent.com/{repository}/refs/heads/autobuild-updates/latest.json");
        let updater = &config["updater"];
        if updater["endpoints"] != serde_json::json!([endpoint]) {
            return Err(Error::Channel);
        }
        let public = updater["pubkey"].as_str().ok_or(Error::Channel)?;
        Ok(Self {
            endpoint,
            key: PublicKey::decode(&decode(public)?).map_err(|_| Error::Channel)?,
            current: Version::parse(current).map_err(|_| Error::Channel)?,
            target: target.into(),
            repository: repository.into(),
        })
    }

    async fn check<F: Future<Output = Result<Vec<u8>>>>(self, get: impl FnOnce(String) -> F) -> Result<Option<Update>> {
        // Struct fields and BTreeMap keys are in the canonical ASCII order signed by Autobuild.
        let mut manifest: Manifest = serde_json::from_slice(&get(self.endpoint).await?).map_err(|_| Error::Manifest)?;
        let signature = signed_name(&manifest.signature, "manifest.json")?;
        self.key
            .verify(
                &serde_json::to_vec(&manifest).map_err(|_| Error::Manifest)?,
                &signature,
                false,
            )
            .map_err(|_| Error::Signature)?;
        if manifest.repository != self.repository {
            return Err(Error::Channel);
        }
        let version = Version::parse(&manifest.version).map_err(|_| Error::Manifest)?;
        if !version.pre.is_empty() || !version.build.is_empty() || manifest.platforms.len() != 10 {
            return Err(Error::Manifest);
        }
        for (target, asset) in &manifest.platforms {
            let name = filename(target, &manifest.version)?;
            if asset.url
                != format!(
                    "https://github.com/{}/releases/download/autobuild-{version}/{name}",
                    self.repository
                )
            {
                return Err(Error::Channel);
            }
            signed_name(&asset.signature, &name)?;
        }
        if version <= self.current {
            return Ok(None);
        }
        let asset = manifest.platforms.remove(&self.target).ok_or(Error::Target)?;
        let name = filename(&self.target, &manifest.version)?;
        Ok(Some(Update {
            name,
            version: manifest.version,
            asset,
            key: self.key,
        }))
    }
}

fn signed_name(encoded: &str, name: &str) -> Result<Signature> {
    let signature = Signature::decode(&decode(encoded)?).map_err(|_| Error::Signature)?;
    if !signature.trusted_comment().ends_with(&format!("\tfile:{name}")) {
        return Err(Error::Signature);
    }
    Ok(signature)
}

fn filename(target: &str, version: &str) -> Result<String> {
    let mut parts = target.split('-');
    let (os, arch, kind) = (parts.next(), parts.next(), parts.next());
    let label = match arch {
        Some("x86_64") => "x64",
        Some("aarch64") => "arm64",
        Some("armv7") if os == Some("linux") => "armv7",
        _ => return Err(Error::Target),
    };
    let suffix = match (os, kind, parts.next()) {
        (Some("windows"), Some("nsis"), None) => "-setup.exe",
        (Some("darwin"), Some("app"), None) => ".app.tar.gz",
        (Some("linux"), Some("deb"), None) => ".deb",
        (Some("linux"), Some("rpm"), None) => ".rpm",
        _ => return Err(Error::Target),
    };
    Ok(format!("clash-{version}-{label}{suffix}"))
}

struct VerifiedPackage {
    rollback: Option<Box<Self>>,
    #[cfg(any(test, target_os = "linux"))]
    digest: String,
    path: std::path::PathBuf,
    #[cfg(windows)]
    _lock: tokio::fs::File,
    _dir: tempfile::TempDir,
}

impl Update {
    async fn download<F: Future<Output = Result<reqwest::Response>>>(
        self,
        get: impl FnOnce(String) -> F,
    ) -> Result<VerifiedPackage> {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let signature = signed_name(&self.asset.signature, &self.name)?;
        let mut verifier = self.key.verify_stream(&signature).map_err(|_| Error::Signature)?;
        let mut response = get(self.asset.url).await?;
        let mut builder = tempfile::Builder::new();
        builder.prefix("cv-update-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let dir = builder.tempdir().map_err(|_| Error::Download)?;
        let path = dir.path().join(self.name);
        let mut file = tokio::fs::File::create_new(&path).await.map_err(|_| Error::Download)?;
        let mut size = 0;
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Download)? {
            size += chunk.len();
            if size > 512 * 1024 * 1024 {
                return Err(Error::Download);
            }
            file.write_all(&chunk).await.map_err(|_| Error::Download)?;
        }
        file.flush().await.map_err(|_| Error::Download)?;
        if size == 0 {
            return Err(Error::Download);
        }
        // Verify the bytes on disk, retaining a read-only handle through UAC
        // on Windows so another process cannot replace the verified EXE.
        drop(file);
        let mut options = tokio::fs::OpenOptions::new();
        #[cfg(windows)]
        options.share_mode(1); // FILE_SHARE_READ
        let mut stored = options.read(true).open(&path).await.map_err(|_| Error::Download)?;
        #[cfg(any(test, target_os = "linux"))]
        use sha2::Digest as _;
        #[cfg(any(test, target_os = "linux"))]
        let mut digest = sha2::Sha256::new();
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let n = stored.read(&mut buffer).await.map_err(|_| Error::Download)?;
            if n == 0 {
                break;
            }
            verifier.update(&buffer[..n]);
            #[cfg(any(test, target_os = "linux"))]
            digest.update(&buffer[..n]);
        }
        verifier.finalize().map_err(|_| Error::Signature)?;
        Ok(VerifiedPackage {
            rollback: None,
            #[cfg(any(test, target_os = "linux"))]
            digest: {
                use std::fmt::Write as _;
                let mut result = String::with_capacity(64);
                for byte in digest.finalize() {
                    write!(result, "{byte:02x}").map_err(|_| Error::Signature)?;
                }
                result
            },
            path,
            #[cfg(windows)]
            _lock: stored,
            _dir: dir,
        })
    }
}

async fn get(url: String) -> Result<reqwest::Response> {
    use reqwest::redirect::Policy;
    use std::time::Duration;
    let manifest = url.starts_with("https://raw.githubusercontent.com/");
    // GitHub redirects immutable release assets to its signed CDN URLs.
    // Never follow a manifest redirect (including a repository rename).
    let policy = Policy::custom(move |attempt| {
        let url = attempt.url();
        if !manifest
            && attempt.previous().len() == 1
            && url.scheme() == "https"
            && url.host_str() == Some("release-assets.githubusercontent.com")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
        {
            attempt.follow()
        } else {
            attempt.stop()
        }
    });
    let response = reqwest::Client::builder()
        .https_only(true)
        .redirect(policy)
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(if manifest { 30 } else { 900 }))
        .build()
        .map_err(|_| Error::Download)?
        .get(url)
        .header("Cache-Control", "no-cache")
        .send()
        .await
        .map_err(|_| Error::Download)?;
    if response.status().is_redirection() {
        return Err(Error::Channel);
    }
    if response.status() != reqwest::StatusCode::OK {
        return Err(Error::Download);
    }
    Ok(response)
}

#[tauri::command]
pub async fn check_app_update(app: tauri::AppHandle) -> super::CmdResult<bool> {
    static ACTIVE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = ACTIVE
        .try_lock()
        .map_err(|_| super::CommandFailure::plain(t!("appUpdate.busy")))?;
    let plugins = serde_json::to_value(&app.config().plugins.0).map_err(super::CommandFailure::plain)?;
    let repository = plugins["autobuild"]["repository"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let current = app.package_info().version.to_string();
    let result = async {
        let bundle = tauri::utils::platform::bundle_type();
        let arch = if cfg!(target_arch = "arm") {
            "armv7"
        } else {
            std::env::consts::ARCH
        };
        let channel = Channel::for_bundle(&plugins, &current, arch, bundle)?;
        let channel_repo = channel.repository.clone();
        let prompt = |version: String| async move {
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.dialog()
                .message(t!(
                    "appUpdate.prompt",
                    current = current,
                    version = version,
                    repository = channel_repo
                ))
                .title("Clash Verge")
                .buttons(MessageDialogButtons::OkCancel)
                .show(move |ok| {
                    let _ = tx.send(ok);
                });
            rx.await.unwrap_or(false)
        };
        match channel.prepare(get, prompt).await? {
            Outcome::Latest => Ok(true),
            Outcome::Cancelled => Ok(false),
            Outcome::Ready(package) => {
                native::install(package).await?;
                Ok(false)
            }
        }
    }
    .await;
    result.map_err(|error| {
        let reason = match error {
            Error::Channel => t!("appUpdate.channel"),
            Error::Manifest => t!("appUpdate.manifest"),
            Error::Target => t!("appUpdate.target"),
            Error::Download => t!("appUpdate.download"),
            Error::Signature => t!("appUpdate.signature"),
            Error::Install => t!("appUpdate.install"),
            Error::RollbackUnavailable => t!("appUpdate.rollbackUnavailable"),
            #[cfg(target_os = "linux")]
            Error::Rollback => t!("appUpdate.rollback"),
            #[cfg(not(windows))]
            Error::Restart => t!("appUpdate.restart"),
        };
        let message = if repository.is_empty() {
            reason.to_string()
        } else {
            format!("{} {}", reason, t!("appUpdate.manual", repository = repository))
        };
        super::CommandFailure::plain(message)
    })
}
