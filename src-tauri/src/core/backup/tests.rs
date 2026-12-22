use super::archive;
use anyhow::Result;
use std::{
    fs,
    io::{Cursor, Read as _, Write as _},
    path::PathBuf,
};

fn device() -> Result<scopeguard::ScopeGuard<PathBuf, impl FnOnce(PathBuf)>> {
    let path = std::env::temp_dir().join(format!("cv-backup-{}", nanoid::nanoid!()));
    fs::create_dir(&path)?;
    let home = scopeguard::guard(path, |dir| {
        let _ = fs::remove_dir_all(dir);
    });
    fs::create_dir(home.join("profiles"))?;
    fs::write(home.join("config.yaml"), "mixed-port: 7890")?;
    fs::write(home.join("verge.yaml"), "language: en\nwebdav_password: LOCAL_SECRET\n")?;
    fs::write(
        home.join("profiles.yaml"),
        "items: [{uid: A, file: A.yaml}, {uid: B, file: B.yaml}]",
    )?;
    fs::write(home.join("profiles/A.yaml"), "cached data")?;
    fs::write(home.join("profiles/B.yaml"), "unsent changes")?;
    Ok(home)
}

#[test]
fn backup_checks_local_binding_each_time_even_when_credentials_are_unreadable() -> Result<()> {
    let home = device()?;
    let sync = home.join("subscription-sync");
    fs::create_dir(&sync)?;
    fs::write(home.join("dns_overrides.yaml"), "private")?;
    for bound in [false, true] {
        if bound {
            fs::write(sync.join("credentials.bin"), "locked")?;
        }
        let bytes = archive::create(&home)?;
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
        let mut names = zip.file_names().collect::<Vec<_>>();
        names.sort_unstable();
        let expected = if bound {
            vec!["config.yaml", "verge.yaml"]
        } else {
            vec![
                "config.yaml",
                "profiles.yaml",
                "profiles/A.yaml",
                "profiles/B.yaml",
                "verge.yaml",
            ]
        };
        assert_eq!(names, expected);
        let mut settings = String::new();
        zip.by_name("verge.yaml")?.read_to_string(&mut settings)?;
        assert!(settings.contains("language: en"));
        assert!(!settings.contains("LOCAL_SECRET"));
    }
    Ok(())
}

#[test]
fn backup_accepts_both_legacy_dns_cache_keys() -> Result<()> {
    let home = device()?;
    let path = home.join("dns_config.yaml");
    for key in ["cache-size", "cache-max-size"] {
        fs::write(&path, format!("{key}: 512"))?;
        let bytes = archive::create(&home)?;
        archive::preview(&home, &bytes)?;
    }
    fs::write(&path, "unknown-field: 512")?;
    assert!(archive::create(&home).is_err());
    Ok(())
}

fn legacy() -> Result<Vec<u8>> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    zip.add_directory("profiles/", options)?;
    for (name, text) in [
        ("verge.yaml", "language: zh\nenable_auto_backup_schedule: true\n"),
        ("config.yaml", "mixed-port: 7900"),
        ("profiles.yaml", "items: [{uid: A, file: A.yaml}]"),
        ("profiles/A.yaml", "old"),
    ] {
        zip.start_file(name, options)?;
        zip.write_all(text.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

#[tokio::test]
async fn legacy_full_restore_and_settings_only_restore_respect_the_current_device() -> Result<()> {
    let home = device()?;
    let sync = home.join("subscription-sync");
    let old = legacy()?;
    let full = archive::preview(&home, &old)?;
    assert!(full.includes_profiles && full.restores_profiles);
    fs::create_dir(&sync)?;
    fs::write(sync.join("binding.json"), "offline")?;
    fs::write(sync.join("baseline"), "A,C")?;
    fs::write(home.join("dns_overrides.yaml"), "confirmed")?;
    let settings = archive::create(&home)?;
    let bound = archive::preview(&home, &old)?;
    assert!(bound.includes_profiles && !bound.restores_profiles);
    assert!(archive::restore(&home, &old, full).await.is_err());
    archive::restore(&home, &old, bound).await?;
    assert_eq!(fs::read_to_string(sync.join("baseline"))?, "A,C");
    assert_eq!(fs::read_to_string(home.join("dns_overrides.yaml"))?, "confirmed");
    let restored = fs::read_to_string(home.join("verge.yaml"))?;
    assert!(
        restored.contains("language: zh") && restored.contains("LOCAL_SECRET") && !restored.contains("auto_backup")
    );
    fs::remove_dir_all(sync)?;
    let scope = archive::preview(&home, &settings)?;
    assert!(!scope.includes_profiles && !scope.restores_profiles);
    archive::restore(&home, &settings, scope).await?;
    assert_eq!(fs::read_to_string(home.join("profiles/A.yaml"))?, "cached data");
    assert_eq!(fs::read_to_string(home.join("profiles/B.yaml"))?, "unsent changes");
    assert!(fs::read_to_string(home.join("profiles.yaml"))?.contains("uid: B"));
    archive::restore(&home, &old, full).await?;
    assert_eq!(fs::read_to_string(home.join("profiles/A.yaml"))?, "old");
    assert!(!fs::read_to_string(home.join("profiles.yaml"))?.contains("uid: B"));
    Ok(())
}

#[tokio::test]
async fn invalid_settings_and_unsafe_entries_are_rejected_before_any_write() -> Result<()> {
    let home = device()?;
    for (path, data) in [
        ("dns_config.yaml", "dns: {rules: ['MATCH,REJECT']}"),
        ("config.yaml", "proxy-groups: []"),
        ("verge.yaml", "profiles: []"),
        ("config.yaml", "tun: {<<: {proxy-providers: {}}}"),
        ("profiles.yaml", "items: [{file: ../verge.yaml}]"),
        ("profiles/../verge.yaml", "bad"),
        ("profiles/..\\verge.yaml", "bad"),
        ("profiles/credentials.bin", "bad"),
        ("subscription-sync/binding.json", "bad"),
        ("dns_overrides.yaml", "bad"),
        ("verge.yaml", "theme_mode: [1,2]"),
        ("verge.yaml", "home_cards: {rules: []}"),
    ] {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, value) in [
            ("config.yaml", "mixed-port: 8888"),
            ("verge.yaml", "language: zh"),
            ("profiles.yaml", "items: []"),
            ("dns_config.yaml", "dns: {}"),
        ]
        .into_iter()
        .filter(|(name, _)| *name != path)
        .chain([(path, data)])
        {
            zip.start_file(name, zip::write::SimpleFileOptions::default())?;
            zip.write_all(value.as_bytes())?;
        }
        let bytes = zip.finish()?.into_inner();
        let scope = archive::preview(&home, &bytes)?;
        assert!(archive::restore(&home, &bytes, scope).await.is_err(), "{path}");
        assert_eq!(fs::read_to_string(home.join("config.yaml"))?, "mixed-port: 7890");
    }
    Ok(())
}

#[cfg(windows)]
#[tokio::test]
async fn write_lock_on_second_file_rolls_back_prior_settings() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt as _;
    let home = device()?;
    let bytes = legacy()?;
    let original = fs::read(home.join("verge.yaml"))?;
    let _locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(home.join("config.yaml"))?;
    let scope = archive::preview(&home, &bytes)?;
    assert!(archive::restore(&home, &bytes, scope).await.is_err());
    assert_eq!(fs::read(home.join("verge.yaml"))?, original);
    assert_eq!(fs::read_to_string(home.join("profiles/A.yaml"))?, "cached data");
    Ok(())
}

#[tokio::test]
async fn local_and_webdav_use_the_same_scope_for_legacy_and_new_backups() -> Result<()> {
    use super::{Storage, WebDavClient, WebDavConfig};
    use std::sync::{Arc, Mutex};
    use warp::{
        Filter as _,
        http::{Method, StatusCode},
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let remote = Arc::new(Mutex::new(Vec::new()));
    let route = warp::method()
        .and(warp::body::bytes())
        .map(move |method: Method, body: bytes::Bytes| {
            let mut file = remote.lock().unwrap_or_else(|e| e.into_inner());
            let mut response = Vec::new();
            let status = match method {
                Method::PUT => {
                    *file = body.to_vec();
                    StatusCode::CREATED
                }
                Method::GET => {
                    response = file.clone();
                    StatusCode::OK
                }
                _ => StatusCode::CREATED,
            };
            drop(file);
            warp::reply::with_status(response, status)
        });
    let server = tokio::spawn(warp::serve(route).incoming(listener).run());
    let dav = WebDavClient {
        config: arc_swap::ArcSwapOption::from(Some(Arc::new(WebDavConfig {
            url: format!("http://{addr}").into(),
            username: "test".into(),
            password: "test".into(),
        }))),
        clients: arc_swap::ArcSwap::from_pointee(Default::default()),
    };
    let folder = device()?;
    for storage in [Storage::Local(folder.to_path_buf()), Storage::WebDav(&dav)] {
        let home = device()?;
        let sync = home.join("subscription-sync");
        fs::create_dir(&sync)?;
        fs::write(sync.join("baseline"), "A,C")?;
        for bytes in [legacy()?, archive::create(&home)?] {
            let name = if archive::preview(&home, &bytes)?.includes_profiles {
                "full.zip"
            } else {
                "settings.zip"
            };
            storage.write(name, bytes).await?;
            let read = storage.read(name).await?;
            let scope = archive::preview(&home, &read)?;
            assert!(!scope.restores_profiles);
            assert_eq!(scope.includes_profiles, name == "full.zip");
            archive::restore(&home, &read, scope).await?;
            assert_eq!(fs::read_to_string(home.join("profiles/B.yaml"))?, "unsent changes");
            assert_eq!(fs::read_to_string(home.join("profiles/A.yaml"))?, "cached data");
            assert_eq!(fs::read_to_string(sync.join("baseline"))?, "A,C");
        }
        assert!(storage.read("../old.zip").await.is_err());
    }
    assert!(Storage::WebDav(&dav).read("..%2Fold.zip").await.is_err());
    server.abort();
    Ok(())
}
