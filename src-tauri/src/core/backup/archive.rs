use crate::config::{IVerge, snapshot, subscription_sync::profiles_allowed};
use anyhow::{Result, bail, ensure};
use serde_yaml_ng::{Mapping, Value};
use std::{
    fs,
    io::{Cursor, Read, Write as _},
    path::Path,
};

const LOCAL_FIELDS: [&str; 5] = [
    "webdav_url",
    "webdav_username",
    "webdav_password",
    "startup_script",
    "enable_dns_settings",
];

fn portable_verge(mut data: Mapping) -> Result<Mapping> {
    for key in LOCAL_FIELDS {
        data.remove(key);
    }
    let settings: IVerge = serde_yaml_ng::from_value(data.into())?;
    let mut result: Mapping = serde_yaml_ng::from_str(&serde_yaml_ng::to_string(&settings)?)?;
    for key in LOCAL_FIELDS {
        result.remove(key);
    }
    Ok(result)
}

pub fn create(home: &Path) -> Result<Vec<u8>> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for name in ["config.yaml", "verge.yaml", "dns_config.yaml"] {
        let path = home.join(name);
        if name == "dns_config.yaml" && !path.try_exists()? {
            continue;
        }
        ensure!(path.symlink_metadata()?.is_file(), "Invalid settings file");
        let bytes = validated_settings(name, &fs::read(path)?, None)?;
        zip.start_file(name, options)?;
        zip.write_all(&bytes)?;
    }
    if profiles_allowed(home) {
        zip.start_file("profiles.yaml", options)?;
        ensure!(
            home.join("profiles").symlink_metadata()?.is_dir(),
            "Invalid profile directory"
        );
        let manifest = home.join("profiles.yaml");
        ensure!(manifest.symlink_metadata()?.is_file(), "Invalid profile list");
        let bytes = fs::read(manifest)?;
        validate_profiles(&bytes)?;
        zip.write_all(&bytes)?;
        for entry in fs::read_dir(home.join("profiles"))? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("Invalid profile filename"))?;
                if !profile_filename(&name) {
                    continue;
                }
                zip.start_file(format!("profiles/{name}"), options)?;
                zip.write_all(&fs::read(entry.path())?)?;
            }
        }
    }
    Ok(zip.finish()?.into_inner())
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupScope {
    pub includes_profiles: bool,
    pub restores_profiles: bool,
}

pub fn preview(home: &Path, bytes: &[u8]) -> Result<BackupScope> {
    inspect(home, Cursor::new(bytes))
}

pub fn inspect(home: &Path, reader: impl Read + std::io::Seek) -> Result<BackupScope> {
    let zip = zip::ZipArchive::new(reader)?;
    let includes_profiles = zip.file_names().any(|name| name == "profiles.yaml");
    Ok(BackupScope {
        includes_profiles,
        restores_profiles: includes_profiles && profiles_allowed(home),
    })
}

fn prepare(home: &Path, bytes: &[u8], expected: BackupScope) -> Result<Vec<(std::path::PathBuf, Vec<u8>)>> {
    let scope = preview(home, bytes)?;
    ensure!(scope == expected, "Backup scope changed. Review the backup again.");
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
    ensure!(
        zip.index_for_name("config.yaml").is_some() && zip.index_for_name("verge.yaml").is_some(),
        "Backup is missing application settings"
    );
    if scope.restores_profiles {
        ensure!(
            home.join("profiles").symlink_metadata()?.is_dir(),
            "Invalid profile directory"
        );
    }
    let mut files = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        let name = entry.name().to_owned();
        ensure!(
            entry.name_raw() == name.as_bytes() && seen.insert(name.to_lowercase()),
            "Duplicate or invalid backup entry"
        );
        ensure!(!entry.is_symlink(), "Unexpected symlink in backup");
        if name == "profiles/" {
            continue;
        }
        if let Some(file) = name.strip_prefix("profiles/") {
            ensure!(
                scope.includes_profiles && profile_filename(file),
                "Invalid profile path in backup"
            );
        }
        if name == "profiles.yaml" || name.starts_with("profiles/") {
            if !scope.restores_profiles {
                continue;
            }
        } else if !matches!(name.as_str(), "config.yaml" | "verge.yaml" | "dns_config.yaml") {
            bail!("Unexpected file in backup");
        }
        ensure!(entry.enclosed_name().is_some(), "Invalid backup path");
        let mut contents = Vec::new();
        let size = entry.size();
        ensure!(size <= isize::MAX as u64, "Invalid file size");
        entry.take(size + 1).read_to_end(&mut contents)?;
        ensure!(contents.len() as u64 == size, "Incorrect backup entry size");
        let path = home.join(&name);
        match path.symlink_metadata() {
            Ok(meta) => ensure!(meta.is_file(), "Invalid destination"),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        match name.as_str() {
            "profiles.yaml" => validate_profiles(&contents)?,
            "verge.yaml" | "config.yaml" | "dns_config.yaml" => {
                contents = validated_settings(&name, &contents, Some(&path))?
            }
            _ => {}
        }
        files.push((path, contents));
    }
    Ok(files)
}

pub async fn restore(home: &Path, bytes: &[u8], expected: BackupScope) -> Result<Vec<snapshot::FileSnapshot>> {
    let mut files = prepare(home, bytes, expected)?;
    if !profiles_allowed(home) {
        // Include this in rollback if any restored setting fails to apply.
        let marker = home.join(crate::config::subscription_sync::RESTORE_RESTART);
        if marker.try_exists()? {
            ensure!(marker.symlink_metadata()?.is_file(), "Invalid restore marker");
        }
        files.push((marker, Vec::new()));
    }
    let paths = files.iter().map(|(path, _)| path.clone()).collect::<Vec<_>>();
    let snapshots = snapshot::capture_files(&paths).await?;
    for (index, (path, data)) in files.into_iter().enumerate() {
        if let Err(err) = crate::utils::help::save_bytes(&path, &data).await {
            if let Err(rollback) = snapshot::restore_files(&snapshots[..index]).await {
                bail!("Restore failed ({err}); rollback also failed ({rollback})");
            }
            return Err(err);
        }
    }
    Ok(snapshots)
}

pub fn single_filename(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !stem.is_empty()
        && !name.ends_with([' ', '.'])
        && !name.contains(['/', '\\', ':', '\0'])
        && !matches!(stem.as_str(), "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$")
        && !((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.chars().count() == 4)
}

fn profile_filename(name: &str) -> bool {
    single_filename(name)
        && name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| matches!(ext.to_ascii_lowercase().as_str(), "js" | "yaml" | "yml"))
}

fn validate_profiles(bytes: &[u8]) -> Result<()> {
    let profiles: crate::config::IProfiles = serde_yaml_ng::from_slice(bytes)?;
    for item in profiles.items.unwrap_or_default() {
        if let Some(file) = item.file {
            ensure!(profile_filename(&file), "Invalid profile filename");
        }
    }
    Ok(())
}

fn check_fields(value: &Value) -> Result<()> {
    match value {
        Value::Mapping(map) => {
            for (key, nested) in map {
                let key = key.as_str().ok_or_else(|| anyhow::anyhow!("Invalid setting name"))?;
                let normalized = key.to_ascii_lowercase().replace('_', "-");
                ensure!(
                    !matches!(
                        normalized.as_str(),
                        "<<" | "profiles"
                            | "proxies"
                            | "proxy-groups"
                            | "proxy-providers"
                            | "rule-providers"
                            | "rules"
                            | "sub-rules"
                            | "script"
                            | "merge"
                            | "subscription-sync"
                            | "gist"
                            | "binding"
                            | "baseline"
                            | "credentials"
                            | "token"
                            | "sync-key"
                    ) && !normalized.starts_with("gist-"),
                    "Unexpected profile or sync field in settings"
                );
                check_fields(nested)?;
            }
        }
        Value::Sequence(seq) => {
            for nested in seq {
                check_fields(nested)?;
            }
        }
        Value::Tagged(_) => bail!("Unexpected YAML tag in settings"),
        _ => {}
    }
    Ok(())
}

fn validated_settings(name: &str, bytes: &[u8], destination: Option<&Path>) -> Result<Vec<u8>> {
    let value: Value = serde_yaml_ng::from_slice(bytes)?;
    check_fields(&value)?;
    let Value::Mapping(mut data) = value else {
        bail!("Invalid settings format")
    };
    if name == "verge.yaml" {
        data = portable_verge(data)?;
        if let Some(path) = destination {
            // Preserve local encrypted WebDAV values. Never take startup commands from a ZIP.
            let local: Mapping = serde_yaml_ng::from_slice(&fs::read(path)?)?;
            for key in LOCAL_FIELDS {
                if let Some(value) = local.get(key) {
                    data.insert(key.into(), value.clone());
                }
            }
        }
    } else {
        for key in data.keys() {
            let key = key.as_str().unwrap_or_default();
            let allowed = if name == "config.yaml" {
                matches!(
                    key,
                    "mixed-port"
                        | "port"
                        | "socks-port"
                        | "redir-port"
                        | "tproxy-port"
                        | "log-level"
                        | "allow-lan"
                        | "ipv6"
                        | "mode"
                        | "external-controller"
                        | "external-controller-unix"
                        | "external-controller-pipe"
                        | "external-controller-cors"
                        | "secret"
                        | "tun"
                        | "unified-delay"
                        | "tunnels"
                        | "dns"
                        | "hosts"
                        | "bind-address"
                        | "tcp-concurrent"
                        | "find-process-mode"
                        | "interface-name"
                        | "geodata-mode"
                        | "global-client-fingerprint"
                )
            } else {
                matches!(
                    key,
                    "dns"
                        | "hosts"
                        | "enable"
                        | "listen"
                        | "ipv6"
                        | "ipv6-timeout"
                        | "prefer-h3"
                        | "respect-rules"
                        | "use-hosts"
                        | "use-system-hosts"
                        | "enhanced-mode"
                        | "fake-ip-range"
                        | "fake-ip-range6"
                        | "fake-ip-filter"
                        | "fake-ip-filter-mode"
                        | "nameserver"
                        | "default-nameserver"
                        | "nameserver-policy"
                        | "fallback"
                        | "fallback-filter"
                        | "proxy-server-nameserver"
                        | "proxy-server-nameserver-policy"
                        | "direct-nameserver"
                        | "direct-nameserver-follow-policy"
                        | "cache-algorithm"
                        | "cache-size"
                        | "fake-ip-ttl"
                )
            };
            ensure!(allowed, "Unsupported setting in {name}");
        }
    }
    Ok(serde_yaml_ng::to_string(&data)?.into_bytes())
}
