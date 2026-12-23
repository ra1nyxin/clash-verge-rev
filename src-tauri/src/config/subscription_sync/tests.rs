use super::SubscriptionSnapshot;
use crate::utils::tmpl;
use anyhow::{Context as _, Result};
use std::fs;
use tempfile::{TempDir, tempdir};

fn device() -> Result<TempDir> {
    let root = tempdir()?;
    let files = root.path().join("profiles");
    fs::create_dir(&files)?;
    fs::write(
        root.path().join("profiles.yaml"),
        "items:
- {uid: Merge, type: merge, file: Merge.yaml}
- {uid: Script, type: script, file: Script.js}
",
    )?;
    fs::write(files.join("Merge.yaml"), tmpl::ITEM_MERGE)?;
    fs::write(files.join("Script.js"), tmpl::ITEM_SCRIPT)?;
    Ok(root)
}

#[test]
fn only_custom_global_overrides_count_as_content() -> Result<()> {
    let root = device()?;
    assert!(SubscriptionSnapshot::capture(root.path())?.is_empty());
    fs::write(root.path().join("profiles/Merge.yaml"), "mixed-port: 1234")?;
    assert!(!SubscriptionSnapshot::capture(root.path())?.is_empty());
    Ok(())
}

fn sample() -> Result<TempDir> {
    use std::io::Write as _;
    let device = device()?;
    let mut list = fs::OpenOptions::new()
        .append(true)
        .open(device.path().join("profiles.yaml"))?;
    list.write_all(b"- {uid: r3, type: rules, file: r3.yaml}
- {uid: s1, type: script, file: s1.js}
- {uid: p1, type: proxies, file: p1.yaml}
- {uid: g1, type: groups, file: g1.yaml}
- {uid: m1, type: merge, file: m1.yaml}
- uid: R1
  name: Remote
  type: remote
  file: R1.yaml
  url: https://example.invalid/sub
  updated: 95302
  extra: {upload: 1, download: 2, total: 3, expire: 4}
  selected: [{name: AUTO, now: Source}]
  option: {rules: r3, groups: g1, proxies: p1, user_agent: example, timeout_seconds: 18, with_proxy: true, danger_accept_invalid_certs: true}
- {uid: L2, type: local, name: Local, file: L2.yaml, option: {script: s1, merge: m1}}
current: R1
")?;
    for (name, body) in [
        ("R1.yaml", "remote-cache"),
        ("L2.yaml", "proxies: []\n# local-body"),
        ("r3.yaml", "prepend: [MATCH]"),
        ("g1.yaml", "append: [groups]"),
        ("p1.yaml", "delete: [nodes]"),
        ("m1.yaml", "mode: rule"),
        ("s1.js", "// local"),
        ("Merge.yaml", "ipv6: true"),
        ("Script.js", "// global"),
    ] {
        fs::write(device.path().join("profiles").join(name), body)?;
    }
    Ok(device)
}

#[test]
fn remote_cache_edits_and_refresh_are_ignored_but_rule_changes_are_synced() -> Result<()> {
    let root = sample()?;
    let fingerprint = || SubscriptionSnapshot::capture(root.path())?.fingerprint();
    let original = fingerprint()?;
    fs::write(root.path().join("profiles/R1.yaml"), "proxies: [edited]")?;
    assert_eq!(original, fingerprint()?);
    fs::remove_file(root.path().join("profiles/R1.yaml"))?;
    assert_eq!(original, fingerprint()?);
    fs::write(root.path().join("profiles/r3.yaml"), "prepend: [changed]")?;
    assert_ne!(original, fingerprint()?);
    Ok(())
}

#[test]
fn two_devices_restore_subscriptions_in_order_without_replacing_device_state() -> Result<()> {
    use crate::config::IProfiles;
    let a = sample()?;
    let b = device()?;
    let root = b.path();
    let list = root.join("profiles.yaml");
    let mut yaml = fs::read_to_string(&list)?;
    yaml.push_str("- {uid: R1, name: Old, type: remote, url: https://example.invalid/sub, file: R1.yaml, selected: [{name: AUTO, now: Target}]}\ncurrent: R1\n");
    fs::write(&list, yaml)?;
    fs::write(root.join("profiles/R1.yaml"), "target-cache")?;
    fs::write(root.join("verge.yaml"), "target-settings")?;
    fs::write(root.join("dns_config.yaml"), "target-dns")?;
    let snapshot = SubscriptionSnapshot::capture(a.path())?;
    snapshot.restore(root)?;
    snapshot.restore(root)?;
    let restored: IProfiles = serde_yaml_ng::from_slice(&fs::read(list)?)?;
    assert_eq!(restored.current.as_deref(), Some("R1"));
    let items = restored.items.unwrap_or_default();
    let profiles: Vec<_> = items
        .iter()
        .filter(|i| matches!(i.itype.as_deref(), Some("local" | "remote")))
        .collect();
    assert_eq!(profiles.len(), 2);
    let remote = profiles[0];
    let local = profiles[1];
    assert_eq!(remote.name.as_deref(), Some("Remote"));
    assert_eq!(local.name.as_deref(), Some("Local"));
    assert_eq!(remote.url.as_deref(), Some("https://example.invalid/sub"));
    assert!(remote.extra.is_none());
    assert_eq!(
        remote
            .selected
            .as_ref()
            .and_then(|s| s.first())
            .and_then(|s| s.now.as_deref()),
        Some("Target")
    );
    let option = remote.option.as_ref().context("missing request options")?;
    assert_eq!(option.user_agent.as_deref(), Some("example"));
    assert_eq!(option.with_proxy, Some(true));
    assert_eq!(option.timeout_seconds, Some(18));
    assert_eq!(option.danger_accept_invalid_certs, Some(true));
    let body = |uid: Option<&str>| -> Result<String> {
        let file = items
            .iter()
            .find(|i| i.uid.as_deref() == uid)
            .and_then(|i| i.file.as_deref())
            .context("Missing file")?;
        Ok(fs::read_to_string(root.join("profiles").join(file))?)
    };
    assert_eq!(body(remote.uid.as_deref())?, "target-cache");
    assert_eq!(body(local.uid.as_deref())?, "proxies: []\n# local-body");
    assert_eq!(body(option.rules.as_deref())?, "prepend: [MATCH]");
    assert_eq!(body(option.groups.as_deref())?, "append: [groups]");
    assert_eq!(body(option.proxies.as_deref())?, "delete: [nodes]");
    let local_opt = local.option.as_ref().context("Missing extensions")?;
    assert_eq!(body(local_opt.script.as_deref())?, "// local");
    assert_eq!(body(local_opt.merge.as_deref())?, "mode: rule");
    assert_eq!(body(Some("Script"))?, "// global");
    assert_eq!(body(Some("Merge"))?, "ipv6: true");
    assert_eq!(fs::read_to_string(root.join("verge.yaml"))?, "target-settings");
    assert_eq!(fs::read_to_string(root.join("dns_config.yaml"))?, "target-dns");
    assert_eq!(
        SubscriptionSnapshot::capture(root)?.fingerprint()?,
        snapshot.fingerprint()?
    );
    Ok(())
}

#[test]
fn only_the_sync_password_can_restore_an_authenticated_snapshot() -> Result<()> {
    use super::SyncCredentials;
    let root = sample()?;
    let snapshot = SubscriptionSnapshot::capture(root.path())?;
    let sender = SyncCredentials::derive("sample-token", "sample-password", None)?;
    let encrypted = sender.seal(&snapshot)?;
    assert_ne!(sender.seal(&snapshot)?, encrypted);
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let wire = STANDARD.decode(&encrypted)?;
    for secret in [
        "https://example.invalid/sub",
        "local-body",
        "sample-token",
        "sample-password",
    ] {
        assert!(!wire.windows(secret.len()).any(|bytes| bytes == secret.as_bytes()));
    }
    let receiver = SyncCredentials::derive("new-token", "sample-password", Some(&encrypted))?;
    let received = receiver.open(&encrypted)?;
    let target = device()?;
    received.restore(target.path())?;
    assert_eq!(
        snapshot.fingerprint()?,
        SubscriptionSnapshot::capture(target.path())?.fingerprint()?
    );
    assert!(
        SyncCredentials::derive("sample-token", "wrong", Some(&encrypted))
            .and_then(|creds| creds.open(&encrypted))
            .is_err()
    );
    let mut damaged = encrypted.clone();
    damaged.replace_range(80..81, if encrypted.as_bytes()[80] == b'A' { "B" } else { "A" });
    assert!(receiver.open(&damaged).is_err());
    assert!(receiver.open(&encrypted[..16]).is_err());
    Ok(())
}

#[test]
fn restart_recovers_credentials_but_missing_keys_never_reset_a_binding() -> Result<()> {
    use super::{CredentialStore, SyncCredentials};
    let device = sample()?;
    let app = device.path().join("app");
    let state = app.join("subscription-sync");
    fs::create_dir_all(&state)?;
    fs::write(state.join("binding.json"), "bound")?;
    let credentials = SyncCredentials::derive("sample-token", "sample-password", None)?;
    let encrypted = credentials.seal(&SubscriptionSnapshot::capture(device.path())?)?;
    CredentialStore::new(&app)?.save(&credentials)?;
    let stored = fs::read(state.join("credentials.bin"))?;
    for secret in ["sample-token", "sample-password"] {
        assert!(!stored.windows(secret.len()).any(|w| w == secret.as_bytes()));
    }
    let store = CredentialStore::new(&app)?;
    let loaded = store.load()?;
    assert_eq!(loaded.token(), "sample-token");
    assert!(!loaded.open(&encrypted)?.is_empty());
    let key = device.path().join("app.subscription-key");
    fs::remove_file(&key)?;
    assert!(store.load().is_err());
    assert!(!key.try_exists()?);
    assert_eq!(fs::read_to_string(state.join("binding.json"))?, "bound");
    store.save(&credentials)?;
    assert!(store.load()?.open(&encrypted).is_ok());
    fs::write(state.join("credentials.bin"), "corrupted")?;
    assert!(store.load().is_err());
    store.clear()?;
    store.clear()?;
    assert!(!key.try_exists()? && !state.join("credentials.bin").try_exists()?);
    Ok(())
}

#[test]
fn corrupted_subscriptions_cannot_turn_cached_files_into_portable_extensions() -> Result<()> {
    let root = sample()?;
    let manifest = root.path().join("profiles.yaml");
    let valid = fs::read_to_string(&manifest)?;
    for damaged in [
        valid.replace("R1.yaml", "../config.yaml"),
        valid.replace("r3.yaml", "R1.yaml"),
        valid.replace("r3.yaml", "r1.yaml"),
        valid.replace("https://example.invalid/sub", "file:///tmp/profile"),
        valid.replace("uid: R1", "uid: ../../escape"),
        valid.replace("uid: R1", "uid: L2"),
    ] {
        fs::write(&manifest, damaged)?;
        assert!(SubscriptionSnapshot::capture(root.path()).is_err());
    }
    fs::write(&manifest, valid)?;
    fs::write(root.path().join("profiles/L2.yaml"), "bad: [")?;
    assert!(SubscriptionSnapshot::capture(root.path()).is_err());
    Ok(())
}

#[test]
fn independent_device_ids_keep_the_target_selection_and_cache_when_an_override_changes() -> Result<()> {
    let source = sample()?;
    let target = sample()?;
    let list = target.path().join("profiles.yaml");
    let yaml = fs::read_to_string(&list)?
        .replace("R1", "R9")
        .replace("Source", "Target");
    fs::write(&list, yaml)?;
    fs::rename(
        target.path().join("profiles/R1.yaml"),
        target.path().join("profiles/R9.yaml"),
    )?;
    let snapshot = SubscriptionSnapshot::capture(source.path())?;
    assert_eq!(
        snapshot.fingerprint()?,
        SubscriptionSnapshot::capture(target.path())?.fingerprint()?
    );
    fs::write(source.path().join("profiles/r3.yaml"), "prepend: [edited]")?;
    let incoming = SubscriptionSnapshot::capture(source.path())?;
    let result = incoming.restore(target.path())?;
    assert_eq!(result.current.as_deref(), Some("R9"));
    let restored = result.items.context("Missing subscriptions")?;
    let target_remote = restored
        .iter()
        .find(|p| p.uid.as_deref() == Some("R9"))
        .context("Missing local ID")?;
    assert_eq!(target_remote.file.as_deref(), Some("R9.yaml"));
    assert_eq!(
        target_remote
            .selected
            .as_ref()
            .and_then(|s| s.first())
            .and_then(|s| s.now.as_deref()),
        Some("Target")
    );
    assert_eq!(
        incoming.fingerprint()?,
        SubscriptionSnapshot::capture(target.path())?.fingerprint()?
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn locked_manifest_rolls_back_staged_profile_changes() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt as _;
    let source = sample()?;
    let target = device()?;
    let root = target.path();
    let old = fs::read(root.join("profiles.yaml"))?;
    let _held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(root.join("profiles.yaml"))?;
    let snapshot = SubscriptionSnapshot::capture(source.path())?;
    assert!(snapshot.restore(root).is_err());
    assert_eq!(fs::read(root.join("profiles.yaml"))?, old);
    assert_eq!(fs::read_dir(root.join("profiles"))?.count(), 2);
    assert!(SubscriptionSnapshot::capture(root)?.is_empty());
    Ok(())
}

use crate::config::{PrfItem, PrfOption};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// A loopback source. Switch it to a valid response for manual retry.
struct Server {
    url: String,
    requests: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

const LIMIT: usize = 4_194_304;
const REALITY: &str = "proxies:
  - name: example
    type: vless
    server: 127.0.0.1
    port: 443
    uuid: 1a2b3c4d-1111-4222-8333-111111111111
    tls: true
    servername: example.invalid
    client-fingerprint: chrome
    reality-opts: {public-key: AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE, short-id: 1234e123}
";

async fn source(len: usize, declared: bool) -> Result<Server> {
    source_with_body(len, declared, REALITY).await
}

async fn source_with_body(len: usize, declared: bool, first: &'static str) -> Result<Server> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/sub", listener.local_addr()?);
    let requests = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&requests);
    let task = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = [0; 4096];
            if socket.read(&mut request).await.is_err() {
                continue;
            }
            let n = count.fetch_add(1, Ordering::Relaxed);
            let size = if n == 0 { len } else { REALITY.len() };
            let length = if declared {
                format!("Content-Length: {size}\r\n")
            } else {
                String::new()
            };
            let header = format!("HTTP/1.1 200 OK\r\n{length}Connection: close\r\n\r\n");
            let mut body = if n == 0 { first } else { REALITY }.as_bytes().to_vec();
            body.resize(size, b' ');
            let _ = socket.write_all(header.as_bytes()).await;
            let _ = socket.write_all(&body).await;
        }
    });
    Ok(Server { url, requests, task })
}

#[tokio::test]
async fn remote_import_counts_bytes_even_without_content_length() -> Result<()> {
    let option = PrfOption {
        merge: Some("m".into()),
        script: Some("s".into()),
        rules: Some("r".into()),
        groups: Some("g".into()),
        proxies: Some("p".into()),
        user_agent: Some("custom".into()),
        timeout_seconds: Some(9),
        with_proxy: Some(false),
        self_proxy: Some(false),
        danger_accept_invalid_certs: Some(false),
        allow_auto_update: Some(false),
        ..Default::default()
    };
    for declared in [false, true] {
        let large = source(LIMIT + 1, declared).await?;
        let err = PrfItem::from_url(&large.url, None, None, Some(&option))
            .await
            .err()
            .context("oversized import accepted")?;
        assert!(err.to_string().contains("4 MiB"));
        assert_eq!(large.requests.load(Ordering::Relaxed), 1);
        let exact = source(LIMIT, declared).await?;
        let imported = PrfItem::from_url(&exact.url, None, None, Some(&option)).await?;
        assert_eq!(imported.option.as_ref(), Some(&option));
        let profile = imported.file_data.context("missing downloaded profile")?;
        assert_eq!(profile.len(), LIMIT);
        let dir = tempdir()?;
        let file = dir.path().join("remote.yaml");
        fs::write(&file, profile.as_bytes())?;
        let config = crate::utils::help::read_mapping(&file).await?;
        if let Some(core) = std::env::var_os("MIHOMO_STABLE") {
            let runtime = dir.path().join("runtime.yaml");
            fs::write(&runtime, serde_yaml_ng::to_string(&config)?)?;
            let status = std::process::Command::new(core)
                .args(["-t", "-d"])
                .arg(dir.path())
                .arg("-f")
                .arg(runtime)
                .status()?;
            assert!(status.success());
        }
        assert_eq!(config["proxies"][0]["reality-opts"]["short-id"], "1234e123");
    }
    Ok(())
}

#[tokio::test]
async fn restore_keeps_failed_subscriptions_and_uses_the_first_available_cache() -> Result<()> {
    let large = source(LIMIT + 1, false).await?;
    let exact = source(LIMIT, true).await?;
    let offline = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let unavailable = format!("http://{}/unreachable", offline.local_addr()?);
    drop(offline);
    let a = sample()?;
    let list = a.path().join("profiles.yaml");
    let yaml = fs::read_to_string(&list)?
        .replace("https://example.invalid/sub", &large.url)
        .replace("with_proxy: true", "with_proxy: false")
        .replace("current: R1", &format!("- {{uid: R3, type: remote, url: {}, file: remote3.yaml}}\n- {{uid: R4, type: remote, url: {unavailable}, file: R4.yaml}}\ncurrent: R1",exact.url));
    fs::write(&list, yaml)?;
    let snapshot = SubscriptionSnapshot::capture(a.path())?;
    let target = device()?;
    let root = target.path();
    let profiles = snapshot.restore_with_downloads(root).await?;
    assert_eq!(profiles.current.as_deref(), Some("L2"));
    let path = |uid: &str| -> Result<std::path::PathBuf> {
        Ok(root
            .join("profiles")
            .join(profiles.get_item(uid)?.file.as_deref().context("missing file name")?))
    };
    assert!(!path("R1")?.exists() && !path("R4")?.exists());
    let config = crate::utils::help::read_mapping(&path("R3")?).await?;
    assert_eq!(config["proxies"][0]["reality-opts"]["short-id"], "1234e123");
    assert_eq!(fs::metadata(path("R3")?)?.len(), 4_194_304);
    let restart: crate::config::IProfiles = serde_yaml_ng::from_slice(&fs::read(root.join("profiles.yaml"))?)?;
    for (uid, reason) in [("R1", "too_large"), ("R4", "unavailable")] {
        assert_eq!(
            serde_json::to_value(restart.get_item(uid)?)?["download_failure"],
            reason
        );
    }
    assert_eq!(
        SubscriptionSnapshot::capture(root)?.fingerprint()?,
        snapshot.fingerprint()?
    );
    snapshot.restore_with_downloads(root).await?;
    assert_eq!(large.requests.load(Ordering::Relaxed), 1);
    assert_eq!(exact.requests.load(Ordering::Relaxed), 1);
    let draft = clash_verge_draft::Draft::new(restart);
    crate::feat::refresh_subscription(&draft, root, "R1", None).await?;
    assert_eq!(large.requests.load(Ordering::Relaxed), 2);
    assert!(draft.data_arc().get_item("R1")?.download_failure.is_none());
    assert_eq!(fs::read_to_string(path("R1")?)?, REALITY);
    assert_eq!(
        SubscriptionSnapshot::capture(root)?.fingerprint()?,
        snapshot.fingerprint()?
    );
    Ok(())
}

#[tokio::test]
async fn manual_refresh_keeps_the_current_cache_on_limit_and_clears_failure_on_retry() -> Result<()> {
    let server = source(LIMIT + 1, true).await?;
    let a = sample()?;
    let b = sample()?;
    for device in [&a, &b] {
        let list = device.path().join("profiles.yaml");
        let yaml = fs::read_to_string(&list)?
            .replace("https://example.invalid/sub", &server.url)
            .replace("with_proxy: true", "with_proxy: false");
        fs::write(&list, yaml)?;
    }
    fs::write(a.path().join("profiles/r3.yaml"), "prepend: [updated]")?;
    let root = b.path();
    // A changed source must be fetched even when the previous URL has a local cache.
    let list = root.join("profiles.yaml");
    fs::write(
        &list,
        fs::read_to_string(&list)?.replace(&server.url, "https://example.invalid/previous"),
    )?;
    let cache = root.join("profiles/R1.yaml");
    fs::write(&cache, "proxies: [cached]")?;
    let snapshot = SubscriptionSnapshot::capture(a.path())?;
    let profiles = snapshot.restore_with_downloads(root).await?;
    assert_eq!(profiles.current.as_deref(), Some("R1"));
    assert_eq!(fs::read_to_string(&cache)?, "proxies: [cached]");
    assert!(profiles.get_item("R1")?.download_failure.is_some());
    let draft = clash_verge_draft::Draft::new(profiles);
    server.requests.store(0, Ordering::Relaxed);
    let error = crate::feat::refresh_subscription(&draft, root, "R1", None)
        .await
        .err()
        .context("oversized update accepted")?;
    assert!(error.to_string().contains("4 MiB"));
    assert_eq!(server.requests.load(Ordering::Relaxed), 1);
    assert_eq!(fs::read_to_string(&cache)?, "proxies: [cached]");
    crate::feat::refresh_subscription(&draft, root, "R1", None).await?;
    let restored: crate::config::IProfiles = serde_yaml_ng::from_slice(&fs::read(root.join("profiles.yaml"))?)?;
    assert!(restored.get_item("R1")?.download_failure.is_none());
    let config = crate::utils::help::read_mapping(&cache).await?;
    assert_eq!(config["proxies"][0]["reality-opts"]["short-id"], "1234e123");
    assert_eq!(
        SubscriptionSnapshot::capture(root)?.fingerprint()?,
        snapshot.fingerprint()?
    );
    Ok(())
}

#[tokio::test]
async fn extension_changes_preserve_local_remote_edits_without_requesting_the_source() -> Result<()> {
    let server = source(REALITY.len(), true).await?;
    let a = sample()?;
    let b = sample()?;
    for device in [&a, &b] {
        let list = device.path().join("profiles.yaml");
        let yaml = fs::read_to_string(&list)?
            .replace("https://example.invalid/sub", &server.url)
            .replace("with_proxy: true", "with_proxy: false");
        fs::write(&list, yaml)?;
    }
    fs::write(a.path().join("profiles/r3.yaml"), "prepend: [updated]")?;
    let root = b.path();
    fs::write(root.join("profiles/R1.yaml"), "proxies: []\n# local edits")?;
    let snapshot = SubscriptionSnapshot::capture(a.path())?;
    let profiles = snapshot.restore_with_downloads(root).await?;
    assert_eq!(server.requests.load(Ordering::Relaxed), 0);
    assert_eq!(profiles.get_item("R1")?.file.as_deref(), Some("R1.yaml"));
    assert_eq!(
        fs::read_to_string(root.join("profiles/R1.yaml"))?,
        "proxies: []\n# local edits"
    );
    assert_eq!(
        SubscriptionSnapshot::capture(root)?.fingerprint()?,
        snapshot.fingerprint()?
    );
    Ok(())
}

#[tokio::test]
async fn malformed_subscription_cannot_replace_an_active_cache() -> Result<()> {
    let invalid = "proxies: 123";
    let server = source_with_body(invalid.len(), true, invalid).await?;
    let a = sample()?;
    let root = a.path();
    let list = root.join("profiles.yaml");
    let yaml = fs::read_to_string(&list)?
        .replace("https://example.invalid/sub", &server.url)
        .replace("with_proxy: true", "with_proxy: false");
    fs::write(&list, &yaml)?;
    let cache = root.join("profiles/R1.yaml");
    fs::write(&cache, REALITY)?;
    let draft = clash_verge_draft::Draft::new(serde_yaml_ng::from_str(&yaml)?);
    let mut routes = Vec::new();
    let result = crate::feat::refresh_subscription_with(&draft, root, "R1", None, async |url, request| {
        let clash = request.self_proxy.unwrap_or(false);
        let system = request.with_proxy.unwrap_or(false);
        routes.push((clash, system));
        if clash || system {
            anyhow::bail!("proxy unavailable");
        }
        PrfItem::download(url, None, None, Some(request)).await
    })
    .await;
    assert!(result.is_err());
    let direct = (false, false);
    let clash_proxy = (true, false);
    let system_proxy = (false, true);
    assert_eq!(routes, [direct, clash_proxy, system_proxy]);
    assert_eq!(fs::read_to_string(cache)?, REALITY);
    Ok(())
}
