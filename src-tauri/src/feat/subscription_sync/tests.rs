#![allow(clippy::unwrap_used)]

use super::{Action, State, Sync};
use crate::{core::backup::archive, utils::tmpl};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    fs,
    sync::{Arc, Mutex},
};
use warp::Filter as _;

#[derive(Default)]
struct Cloud {
    gists: Vec<Value>,
    writes: Vec<Value>,
    race: bool,
    delayed_reads: Vec<Value>,
    unauthorized: bool,
    fail_page: bool,
    reads: usize,
}

async fn github() -> Result<(String, Arc<Mutex<Cloud>>)> {
    let shared = Arc::new(Mutex::new(Cloud::default()));
    let state = Arc::clone(&shared);
    let route = warp::method()
        .and(warp::path::full())
        .and(warp::query::<std::collections::HashMap<String, String>>())
        .and(warp::body::bytes())
        .map(
            move |method: warp::http::Method,
                  path: warp::path::FullPath,
                  query: std::collections::HashMap<String, String>,
                  body: bytes::Bytes| {
                let mut cloud = state.lock().unwrap();
                let id = path.as_str().trim_start_matches("/gists/");
                use warp::http::StatusCode;
                if cloud.unauthorized {
                    return warp::reply::with_status("expired", StatusCode::UNAUTHORIZED).into_response();
                }
                if method == "GET" && path.as_str() != "/gists" && !cloud.gists.iter().any(|g| g["id"] == id) {
                    return warp::reply::with_status("missing", StatusCode::NOT_FOUND).into_response();
                }
                if method == "GET" {
                    cloud.reads += 1;
                }
                let list = path.as_str() == "/gists" && method == "GET";
                let more = list && cloud.gists.len() > 1 && query.get("page").is_none_or(|p| p == "1");
                let reply = match method.as_str() {
                    "GET" if more => json!(&cloud.gists[..1]),
                    "GET" if list && cloud.fail_page => Value::Null,
                    "GET" if list && cloud.gists.len() > 1 => json!(&cloud.gists[1..]),
                    "GET" if path.as_str() == "/gists" => json!(cloud.gists),
                    "GET" if !cloud.delayed_reads.is_empty() => cloud.delayed_reads.pop().unwrap(),
                    "GET" => cloud
                        .gists
                        .iter()
                        .find(|g| g["id"] == id)
                        .cloned()
                        .unwrap_or(Value::Null),
                    "POST" | "PATCH" => {
                        let mut gist: Value = serde_json::from_slice(&body).unwrap();
                        cloud.writes.push(gist.clone());
                        gist["files"].as_object_mut().unwrap().retain(|_, v| !v.is_null());
                        let id = if method == "POST" {
                            format!("{:x}", cloud.gists.len() + 1)
                        } else {
                            id.to_owned()
                        };
                        gist["id"] = json!(id);
                        gist["public"] = json!(false);
                        gist["history"] = json!([{"version":cloud.writes.len().to_string()}]);
                        if let Some(previous) = cloud.gists.iter().find(|g| g["id"] == id) {
                            gist["history"]
                                .as_array_mut()
                                .unwrap()
                                .extend(previous["history"].as_array().unwrap().iter().cloned());
                        }
                        cloud.gists.retain(|g| g["id"] != id);
                        cloud.gists.push(gist);
                        json!({"id":id})
                    }
                    _ => unreachable!(),
                };
                if method == "GET" && path.as_str() != "/gists" && cloud.race {
                    cloud.race = false;
                    cloud.gists[0]["history"][0]["version"] = json!("newer");
                }
                drop(cloud);
                use warp::Reply as _;
                let mut response = warp::reply::json(&reply).into_response();
                if more {
                    response.headers_mut().insert(
                        "link",
                        r#"<https://api.github.com/gists?per_page=100&page=2>; rel="next""#
                            .parse()
                            .unwrap(),
                    );
                }
                response
            },
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(warp::serve(route).incoming(listener).run());
    Ok((format!("http://{addr}"), shared))
}

fn device(root: &std::path::Path, api: &str) -> Result<Sync> {
    let files = root.join("profiles");
    fs::create_dir_all(&files)?;
    fs::write(
        root.join("profiles.yaml"),
        "items:
- {uid: Merge, type: merge, file: Merge.yaml}
- {uid: Script, type: script, file: Script.js}
",
    )?;
    fs::write(files.join("Merge.yaml"), tmpl::ITEM_MERGE)?;
    fs::write(files.join("Script.js"), tmpl::ITEM_SCRIPT)?;
    fs::write(root.join("config.yaml"), "{}")?;
    fs::write(root.join("verge.yaml"), "{}")?;
    Ok(Sync::isolated(root, api))
}

fn bind() -> Action {
    Action::Bind {
        token: "test-token".into(),
        password: "sync-password".into(),
        id: None,
    }
}

async fn synced_devices() -> Result<(tempfile::TempDir, Sync, Sync, Arc<Mutex<Cloud>>)> {
    let temp = tempfile::tempdir()?;
    let (url, server) = github().await?;
    let a = device(&temp.path().join("a"), &url)?;
    let b = device(&temp.path().join("b"), &url)?;
    edit(&a, "custom: first")?;
    assert_eq!(a.execute(bind()).await.state, State::Synced);
    assert_eq!(b.execute(bind()).await.state, State::Synced);
    Ok((temp, a, b, server))
}

#[tokio::test]
async fn manual_sync_uploads_local_changes_but_never_resolves_a_conflict() -> Result<()> {
    let (_temp, a, b, server) = synced_devices().await?;
    edit(&a, "custom: cloud")?;
    assert_eq!(a.execute(Action::Sync).await.state, State::Synced);
    edit(&b, "custom: local")?;
    assert_eq!(b.execute(Action::Sync).await.state, State::Conflict);
    assert_eq!(b.execute(Action::Sync).await.state, State::Conflict);
    assert_eq!(read_merge(&b)?, "custom: local");
    assert_eq!(server.lock().unwrap().writes.len(), 2);
    Ok(())
}

#[tokio::test]
async fn manual_sync_checks_for_cloud_changes_even_when_local_is_unchanged() -> Result<()> {
    let (_temp, a, b, server) = synced_devices().await?;
    edit(&a, "custom: second")?;
    assert_eq!(a.execute(Action::Changed).await.state, State::Synced);
    let action = serde_json::from_str(r#"{"kind":"sync"}"#)?;
    assert_eq!(b.execute(action).await.state, State::Synced);
    assert_eq!(read_merge(&b)?, "custom: second");
    assert_eq!(server.lock().unwrap().writes.len(), 2);
    Ok(())
}

#[tokio::test]
async fn secret_gist_restores_another_device_without_echo_or_plaintext() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (url, server) = github().await?;
    let first = device(&temp.path().join("one"), &url)?;
    let second = device(&temp.path().join("two"), &url)?;
    fs::write(first.root.join("profiles/Merge.yaml"), "secret: private-override")?;
    assert_eq!(first.execute(bind()).await.state, State::Synced);
    assert!(!super::profiles_allowed(&first.root));
    assert_eq!(second.execute(bind()).await.state, State::Synced);
    let restored: crate::config::IProfiles = serde_yaml_ng::from_slice(&fs::read(second.root.join("profiles.yaml"))?)?;
    let file = restored.get_item("Merge")?.file.as_deref().unwrap();
    assert_eq!(
        fs::read_to_string(second.root.join("profiles").join(file))?,
        "secret: private-override"
    );
    let writes = server.lock().unwrap().writes.clone();
    assert_eq!(writes.len(), 1);
    let upload = &writes[0];
    assert_eq!(upload["public"], false);
    for private in ["private-override", "test-token", "sync-password"] {
        assert!(!upload.to_string().contains(private));
    }
    Ok(())
}

#[tokio::test]
async fn waiting_device_creates_on_first_edit_then_syncs_one_sided_edits() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (url, server) = github().await?;
    let a = device(&temp.path().join("a"), &url)?;
    let b = device(&temp.path().join("b"), &url)?;
    assert_eq!(a.execute(bind()).await.state, State::Waiting);
    assert!(server.lock().unwrap().writes.is_empty());
    edit(&a, "custom: one")?;
    assert_eq!(a.execute(Action::Changed).await.state, State::Synced);
    edit(&b, "custom: one")?;
    assert_eq!(b.execute(bind()).await.state, State::Synced);
    assert_eq!(server.lock().unwrap().writes.len(), 1);
    edit(&b, "custom: two")?;
    assert_eq!(b.execute(Action::Changed).await.state, State::Synced);
    let restart = Sync::isolated(&a.root, &url);
    assert_eq!(restart.execute(Action::Startup).await.state, State::Synced);
    assert_eq!(read_merge(&a)?, "custom: two");
    restart.execute(Action::Changed).await;
    assert_eq!(server.lock().unwrap().writes.len(), 2);
    Ok(())
}

fn merge_file(sync: &Sync) -> Result<std::path::PathBuf> {
    let profiles: crate::config::IProfiles = serde_yaml_ng::from_slice(&fs::read(sync.root.join("profiles.yaml"))?)?;
    Ok(sync
        .root
        .join("profiles")
        .join(profiles.get_item("Merge")?.file.as_deref().unwrap()))
}

fn edit(sync: &Sync, text: &str) -> Result<()> {
    fs::write(merge_file(sync)?, text)?;
    Ok(())
}

fn read_merge(sync: &Sync) -> Result<String> {
    Ok(fs::read_to_string(merge_file(sync)?)?)
}

#[tokio::test]
async fn divergent_devices_keep_both_versions_through_backup_restart_and_conflict_resolution() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (url, server) = github().await?;
    let a = device(&temp.path().join("a"), &url)?;
    let b = device(&temp.path().join("b"), &url)?;
    let old = archive::create(&b.root)?;
    edit(&a, "custom: first")?;
    edit(&b, "custom: second")?;
    assert_eq!(a.execute(bind()).await.state, State::Synced);
    assert_eq!(b.execute(bind()).await.state, State::Conflict);
    let scope = archive::preview(&b.root, &old)?;
    assert!(!scope.restores_profiles);
    archive::restore(&b.root, &old, scope).await?;
    assert_eq!(read_merge(&b)?, "custom: second");
    let b = Sync::isolated(&b.root, &url);
    assert_eq!(b.execute(Action::Startup).await.state, State::Conflict);
    assert_eq!(server.lock().unwrap().writes.len(), 1);
    assert_eq!(b.execute(Action::Pull).await.state, State::Synced);
    assert_eq!(read_merge(&b)?, "custom: first");
    edit(&a, "custom: third")?;
    edit(&b, "custom: fourth")?;
    assert_eq!(a.execute(Action::Changed).await.state, State::Synced);
    assert_eq!(b.execute(Action::Changed).await.state, State::Conflict);
    edit(&a, "custom: fifth")?;
    assert_eq!(a.execute(Action::Changed).await.state, State::Synced);
    assert_eq!(b.execute(Action::Push).await.state, State::Conflict);
    assert_eq!(server.lock().unwrap().writes.len(), 3);
    assert_eq!(b.execute(Action::Push).await.state, State::Synced);
    assert_eq!(a.execute(Action::Startup).await.state, State::Synced);
    assert_eq!(read_merge(&a)?, "custom: fourth");
    Ok(())
}

#[tokio::test]
async fn changed_head_between_read_and_upload_stops_the_write() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (url, server) = github().await?;
    let a = device(&temp.path().join("a"), &url)?;
    edit(&a, "custom: initial")?;
    assert_eq!(a.execute(bind()).await.state, State::Synced);
    edit(&a, "custom: unpublished")?;
    server.lock().unwrap().race = true;
    assert_eq!(a.execute(Action::Changed).await.state, State::Conflict);
    assert_eq!(server.lock().unwrap().writes.len(), 1);
    assert_eq!(read_merge(&a)?, "custom: unpublished");
    Ok(())
}

#[tokio::test]
async fn discovery_requires_complete_pages_and_user_choice_before_binding() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (url, server) = github().await?;
    let a = device(&temp.path().join("a"), &url)?;
    let b = device(&temp.path().join("b"), &url)?;
    edit(&a, "custom: first")?;
    assert_eq!(a.execute(bind()).await.state, State::Synced);
    {
        let mut cloud = server.lock().unwrap();
        let mut second = cloud.gists[0].clone();
        second["id"] = json!("2");
        cloud.gists.push(second);
        cloud.fail_page = true;
    }
    assert_eq!(b.execute(bind()).await.state, State::Incomplete);
    server.lock().unwrap().fail_page = false;
    let status = b.execute(bind()).await;
    assert_eq!(status.choices, vec!["1", "2"]);
    assert!(!status.bound);
    let select = |password: &str| Action::Bind {
        token: "test-token".into(),
        password: password.into(),
        id: Some("2".into()),
    };
    assert_eq!(b.execute(select("incorrect")).await.state, State::Decrypt);
    assert!(super::profiles_allowed(&b.root));
    assert_eq!(b.execute(select("sync-password")).await.state, State::Synced);
    edit(&b, "custom: chosen")?;
    assert_eq!(b.execute(Action::Changed).await.state, State::Synced);
    assert_eq!(a.execute(Action::Startup).await.state, State::Synced);
    assert_eq!(read_merge(&a)?, "custom: first");
    assert_eq!(server.lock().unwrap().writes.len(), 2);
    Ok(())
}

#[tokio::test]
async fn paused_sync_keeps_local_changes_until_reauthentication_or_explicit_unbind() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (url, server) = github().await?;
    let a = device(&temp.path().join("a"), &url)?;
    edit(&a, "custom: first")?;
    assert_eq!(a.execute(bind()).await.state, State::Synced);
    edit(&a, "custom: local")?;
    let offline = Sync::isolated(&a.root, "http://127.0.0.1:0");
    assert_eq!(offline.execute(Action::Startup).await.state, State::Offline);
    server.lock().unwrap().unauthorized = true;
    assert_eq!(a.execute(Action::Startup).await.state, State::Token);
    server.lock().unwrap().unauthorized = false;
    fs::remove_file(temp.path().join("a.subscription-key"))?;
    assert_eq!(a.execute(Action::Startup).await.state, State::Storage);
    assert!(!super::profiles_allowed(&a.root));
    assert_eq!(server.lock().unwrap().writes.len(), 1);
    assert_eq!(a.execute(bind()).await.state, State::Synced);
    let good = server.lock().unwrap().gists.pop().unwrap();
    assert_eq!(a.execute(Action::Startup).await.state, State::Missing);
    let mut corrupt = good.clone();
    corrupt["files"]["clash-verge-rev.subscriptions.v1.enc"]["content"] = json!("corrupt");
    server.lock().unwrap().gists.push(corrupt);
    assert_eq!(a.execute(Action::Startup).await.state, State::Decrypt);
    server.lock().unwrap().gists = vec![good.clone()];
    fs::write(a.root.join("subscription-sync/binding.json"), "invalid")?;
    assert_eq!(a.execute(Action::Startup).await.state, State::Storage);
    assert!(!super::profiles_allowed(&a.root));
    assert_eq!(read_merge(&a)?, "custom: local");
    assert_eq!(a.execute(Action::Unbind).await.state, State::Unbound);
    assert!(super::profiles_allowed(&a.root));
    assert!(!temp.path().join("a.subscription-key").exists());
    assert_eq!(server.lock().unwrap().gists, vec![good]);
    assert_eq!(server.lock().unwrap().writes.len(), 2);
    Ok(())
}
#[tokio::test]
async fn startup_checks_once_and_partial_download_waits_for_manual_retry_without_echo() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    let route = warp::path("sub").map(move || {
        if seen.fetch_add(1, Ordering::SeqCst) == 0 {
            "invalid"
        } else {
            "proxies: []\nrules: []\n"
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let source = format!("http://{}/sub", listener.local_addr()?);
    tokio::spawn(warp::serve(route).incoming(listener).run());
    let temp = tempfile::tempdir()?;
    let (url, server) = github().await?;
    let a = device(&temp.path().join("a"), &url)?;
    let b = device(&temp.path().join("b"), &url)?;
    use std::io::Write as _;
    writeln!(
        fs::OpenOptions::new().append(true).open(a.root.join("profiles.yaml"))?,
        "- {{uid: R1, type: remote, url: {source}, file: R1.yaml, option: {{with_proxy: false}}}}"
    )?;
    fs::write(a.root.join("profiles/R1.yaml"), "private-cache")?;
    assert_eq!(a.execute(bind()).await.state, State::Synced);
    assert_eq!(b.execute(bind()).await.state, State::Partial);
    assert_eq!(b.execute(Action::Status).await.state, State::Partial);
    let read = server.lock().unwrap().reads;
    fs::write(a.root.join("profiles/R1.yaml"), "private-edit")?;
    a.execute(Action::Changed).await;
    assert_eq!(server.lock().unwrap().reads, read);
    let b = Sync::isolated(&b.root, &url);
    b.execute(Action::Startup).await;
    assert_eq!(server.lock().unwrap().reads, read + 1);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let profiles: crate::config::IProfiles = serde_yaml_ng::from_slice(&fs::read(b.root.join("profiles.yaml"))?)?;
    assert!(profiles.get_item("R1")?.download_failure.is_some());
    let draft = clash_verge_draft::Draft::new(profiles);
    crate::feat::refresh_subscription(&draft, &b.root, "R1", None).await?;
    assert!(draft.data_arc().get_item("R1")?.download_failure.is_none());
    assert_eq!(count.load(Ordering::SeqCst), 2);
    b.execute(Action::Changed).await;
    let writes = server.lock().unwrap().writes.clone();
    assert_eq!(writes.len(), 1);
    for secret in [&source[..], "private-cache", "private-edit"] {
        assert!(!writes[0].to_string().contains(secret));
    }
    Ok(())
}
#[tokio::test]
async fn large_snapshots_do_not_depend_on_inline_gist_content_or_write_history() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (url, server) = github().await?;
    let a = device(&temp.path().join("a"), &url)?;
    let b = device(&temp.path().join("b"), &url)?;
    let large = format!("custom: {}", "a".repeat(4_194_305));
    edit(&a, &large)?;
    assert_eq!(a.execute(bind()).await.state, State::Synced);
    let head = server.lock().unwrap().gists[0].clone();
    assert!(
        head["files"]
            .as_object()
            .unwrap()
            .values()
            .all(|f| f["content"].as_str().unwrap().len() <= 1_000_000)
    );
    server.lock().unwrap().gists[0]["files"]["clash-verge-rev.subscriptions.v1.enc"]["truncated"] = json!(true);
    assert_eq!(b.execute(bind()).await.state, State::Incomplete);
    assert!(super::profiles_allowed(&b.root));
    server.lock().unwrap().gists = vec![head];
    assert_eq!(b.execute(bind()).await.state, State::Synced);
    assert!(read_merge(&b)? == large);
    edit(&a, "custom: small")?;
    assert_eq!(a.execute(Action::Changed).await.state, State::Synced);
    assert_eq!(b.execute(Action::Startup).await.state, State::Synced);
    assert_eq!(read_merge(&b)?, "custom: small");
    Ok(())
}

#[tokio::test]
async fn incomplete_binding_must_not_rediscover_or_create_a_replacement() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (url, server) = github().await?;
    let a = device(&temp.path().join("a"), &url)?;
    edit(&a, "custom: first")?;
    assert_eq!(a.execute(bind()).await.state, State::Synced);
    fs::write(a.root.join("subscription-sync/binding.json"), "{}")?;
    server.lock().unwrap().gists.clear();
    assert_eq!(a.execute(Action::Startup).await.state, State::Storage);
    assert_eq!(server.lock().unwrap().writes.len(), 1);
    assert!(!super::profiles_allowed(&a.root));
    Ok(())
}

#[cfg(windows)]
#[tokio::test]
async fn failed_pull_preserves_the_local_manifest_and_retries_from_the_previous_baseline() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt as _;
    let temp = tempfile::tempdir()?;
    let (url, server) = github().await?;
    let a = device(&temp.path().join("a"), &url)?;
    let b = device(&temp.path().join("b"), &url)?;
    edit(&a, "custom: first")?;
    assert_eq!(a.execute(bind()).await.state, State::Synced);
    assert_eq!(b.execute(bind()).await.state, State::Synced);
    edit(&a, "custom: change")?;
    assert_eq!(a.execute(Action::Changed).await.state, State::Synced);
    let path = b.root.join("profiles.yaml");
    let before = fs::read(&path)?;
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(&path)?;
    assert_eq!(b.execute(Action::Startup).await.state, State::Local);
    assert_eq!(fs::read(&path)?, before);
    assert_eq!(read_merge(&b)?, "custom: first");
    drop(held);
    let restart = Sync::isolated(&b.root, &url);
    assert_eq!(restart.execute(Action::Startup).await.state, State::Synced);
    assert_eq!(read_merge(&b)?, "custom: change");
    assert_eq!(server.lock().unwrap().writes.len(), 2);
    Ok(())
}

#[tokio::test]
async fn bound_startup_preserves_unavailable_manifest() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (url, server) = github().await?;
    let a = device(temp.path(), &url)?;
    edit(&a, "custom: keep")?;
    assert_eq!(a.execute(bind()).await.state, State::Synced);
    let path = a.root.join("profiles.yaml");
    fs::remove_file(&path)?;
    for broken in [None, Some("{}"), Some("items: null"), Some("items: [")] {
        if let Some(text) = broken {
            fs::write(&path, text)?;
        }
        let profiles = crate::config::IProfiles::load_at_startup(&a.root).await;
        assert!(
            profiles.items.is_none(),
            "must skip template initialization and cleanup"
        );
        assert_eq!(fs::read_to_string(&path).ok().as_deref(), broken);
        let restart = Sync::isolated(&a.root, &url);
        assert_eq!(restart.execute(Action::Startup).await.state, State::Local);
        assert_eq!(restart.execute(Action::Changed).await.state, State::Local);
    }
    assert_eq!(server.lock().unwrap().writes.len(), 1);
    Ok(())
}

#[tokio::test]
async fn restoring_settings_skips_only_the_immediate_restart() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (url, server) = github().await?;
    let a = device(temp.path(), &url)?;
    edit(&a, "custom: synced")?;
    assert_eq!(a.execute(bind()).await.state, State::Synced);
    let archive = archive::create(&a.root)?;
    let scope = archive::preview(&a.root, &archive)?;
    edit(&a, "custom: pending")?;
    archive::restore(&a.root, &archive, scope).await?;
    let reads = server.lock().unwrap().reads;
    Sync::isolated(&a.root, &url).execute(Action::Startup).await;
    assert_eq!(server.lock().unwrap().reads, reads);
    assert_eq!(server.lock().unwrap().writes.len(), 1);
    assert_eq!(read_merge(&a)?, "custom: pending");
    assert_eq!(
        Sync::isolated(&a.root, &url).execute(Action::Startup).await.state,
        State::Synced
    );
    assert_eq!(server.lock().unwrap().writes.len(), 2);
    Ok(())
}

#[tokio::test]
async fn overlapping_writes_preserve_both_devices_until_explicit_resolution() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (url, server) = github().await?;
    let a = device(&temp.path().join("a"), &url)?;
    let b = device(&temp.path().join("b"), &url)?;
    edit(&a, "custom: base")?;
    assert_eq!(a.execute(bind()).await.state, State::Synced);
    assert_eq!(b.execute(bind()).await.state, State::Synced);
    let base = server.lock().unwrap().gists[0].clone();
    edit(&a, "custom: first")?;
    edit(&b, "custom: second")?;
    assert_eq!(a.execute(Action::Changed).await.state, State::Synced);
    // Both B reads finished before A wrote. B's PATCH lands just after A verified its write.
    server.lock().unwrap().delayed_reads = vec![base.clone(), base];
    assert_eq!(b.execute(Action::Changed).await.state, State::Conflict);
    let a = Sync::isolated(&a.root, &url);
    let b = Sync::isolated(&b.root, &url);
    assert_eq!(a.execute(Action::Startup).await.state, State::Conflict);
    assert_eq!(b.execute(Action::Startup).await.state, State::Conflict);
    assert_eq!(read_merge(&a)?, "custom: first");
    assert_eq!(read_merge(&b)?, "custom: second");
    assert_eq!(server.lock().unwrap().writes.len(), 3);
    assert_eq!(a.execute(Action::Push).await.state, State::Synced);
    assert_eq!(b.execute(Action::Startup).await.state, State::Conflict);
    assert_eq!(b.execute(Action::Pull).await.state, State::Synced);
    assert_eq!(read_merge(&b)?, "custom: first");
    Ok(())
}
