#![allow(clippy::unwrap_used)]

// Temporary Tauri test key, discarded after signing. Each artifact is the
// UTF-8 platform key. invalid.json re-signs the mutations applied below.
use super::*;
use serde_json::json;
use std::cell::RefCell;

const ENDPOINT: &str = "https://raw.githubusercontent.com/sample/fork/refs/heads/autobuild-updates/latest.json";

#[tokio::test]
async fn only_a_manual_check_reads_the_pinned_manifest_and_cancel_skips_download() {
    let requests = RefCell::new(Vec::new());
    let channel = Channel::new(&config(), "2.6.65", "windows-x86_64-nsis").unwrap();
    assert!(requests.borrow().is_empty());
    let update = channel
        .check(|url| {
            requests.borrow_mut().push(url);
            async { Ok(include_bytes!("latest.json").to_vec()) }
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(update.version, "2.6.129");
    drop(update);
    assert_eq!(*requests.borrow(), [ENDPOINT]);
}

fn config() -> Value {
    json!({
        "autobuild": {"repository":"sample/fork"},
        "updater":{"endpoints":[ENDPOINT],"pubkey":include_str!("fixture.pub").trim()}
    })
}

async fn latest(_: String) -> Result<Vec<u8>> {
    Ok(include_bytes!("latest.json").to_vec())
}

#[tokio::test]
async fn confirmation_hands_off_only_the_selected_signed_package_and_removes_the_download() {
    for (target, name) in [
        ("windows-x86_64-nsis", "clash-2.6.129-x64-setup.exe"),
        ("windows-aarch64-nsis", "clash-2.6.129-arm64-setup.exe"),
        ("darwin-x86_64-app", "clash-2.6.129-x64.app.tar.gz"),
        ("darwin-aarch64-app", "clash-2.6.129-arm64.app.tar.gz"),
        ("linux-x86_64-deb", "clash-2.6.129-x64.deb"),
        ("linux-x86_64-rpm", "clash-2.6.129-x64.rpm"),
        ("linux-aarch64-deb", "clash-2.6.129-arm64.deb"),
        ("linux-aarch64-rpm", "clash-2.6.129-arm64.rpm"),
        ("linux-armv7-deb", "clash-2.6.129-armv7.deb"),
        ("linux-armv7-rpm", "clash-2.6.129-armv7.rpm"),
    ] {
        let channel = Channel::new(&config(), "2.6.65", target).unwrap();
        let update = channel.check(latest).await.unwrap().unwrap();
        let package = update
            .download(|url| async move {
                assert_eq!(
                    url,
                    format!("https://github.com/sample/fork/releases/download/autobuild-2.6.129/{name}")
                );
                Ok(tauri::http::Response::new(target.to_string()).into())
            })
            .await
            .unwrap();
        let path = package.path.clone();
        assert_eq!(path.file_name().unwrap(), name);
        assert_eq!(package.digest.len(), 64);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), target);
        drop(package);
        assert!(!path.exists());
    }
}

#[tokio::test]
async fn even_a_valid_signature_cannot_redirect_the_client_or_swap_packages() {
    let signatures: Value = serde_json::from_str(include_str!("invalid.json")).unwrap();
    for variant in ["source", "arch", "missing", "version", "file"] {
        let mut manifest: Value = serde_json::from_str(include_str!("latest.json")).unwrap();
        let win = "windows-x86_64-nsis";
        let platforms = &mut manifest["platforms"];
        match variant {
            "source" => {
                platforms[win]["url"] = json!(
                    "https://github.com/foreign/fork/releases/download/autobuild-2.6.129/clash-2.6.129-x64-setup.exe"
                )
            }
            "arch" => platforms[win]["signature"] = platforms["windows-aarch64-nsis"]["signature"].clone(),
            "missing" => {
                platforms.as_object_mut().unwrap().remove("linux-x86_64-rpm");
            }
            "version" => manifest["version"] = json!("2.6.129+foo"),
            _ => {}
        }
        manifest["manifestSignature"] = signatures[variant].clone();
        let channel = Channel::new(&config(), "2.6.65", win).unwrap();
        let result = channel
            .check(|_| async { Ok(serde_json::to_vec(&manifest).unwrap()) })
            .await;
        assert!(result.is_err(), "{variant}");
    }
}

#[tokio::test]
async fn the_installed_bundle_decides_whether_a_newer_release_can_be_offered() {
    use tauri::utils::config::BundleType;
    for version in ["2.6.129", "2.6.130", "2.7.1"] {
        let channel = Channel::for_bundle(&config(), version, "x86_64", Some(BundleType::Deb)).unwrap();
        assert!(channel.check(latest).await.unwrap().is_none());
    }
    for (arch, bundle) in [
        ("arm", None),
        ("i686", Some(BundleType::Nsis)),
        ("aarch64", Some(BundleType::AppImage)),
    ] {
        assert!(matches!(
            Channel::for_bundle(&config(), "2.6.65", arch, bundle),
            Err(Error::Target)
        ));
    }
}

#[tokio::test]
async fn the_manual_command_never_hands_off_a_cancelled_incomplete_or_untrusted_update() {
    use tauri::utils::config::BundleType;
    for case in ["cancel", "corrupt", "offline", "manifest", "complete"] {
        let mut requests = Vec::new();
        let channel = Channel::for_bundle(&config(), "2.6.65", "x86_64", Some(BundleType::Nsis)).unwrap();
        let result = channel
            .prepare(
                |url| {
                    requests.push(url.clone());
                    async move {
                        let body = if url == ENDPOINT {
                            let json = include_str!("latest.json");
                            if case == "manifest" {
                                json.replace("2.6.129", "2.6.130")
                            } else {
                                json.to_string()
                            }
                        } else {
                            match case {
                                "offline" => return Err(Error::Download),
                                "corrupt" => "windows-aarch64-nsis".to_string(),
                                _ => "windows-x86_64-nsis".to_string(),
                            }
                        };
                        Ok(tauri::http::Response::new(body).into())
                    }
                },
                |version| async move {
                    assert_eq!(version, "2.6.129");
                    case != "cancel"
                },
            )
            .await;
        assert_eq!(
            requests.len(),
            if matches!(case, "cancel" | "manifest") { 1 } else { 2 }
        );
        match case {
            "cancel" => assert!(matches!(result, Ok(Outcome::Cancelled))),
            "offline" => assert!(matches!(result, Err(Error::Download))),
            "complete" => assert!(matches!(result, Ok(Outcome::Ready(_)))),
            _ => assert!(matches!(result, Err(Error::Signature))),
        }
    }
}

#[tokio::test]
async fn linux_confirmation_requires_a_signed_rollback_for_the_installed_version() {
    for kind in ["deb", "rpm"] {
        let target = format!("linux-x86_64-{kind}");
        let channel = Channel::new(&config(), "2.6.65", &target).unwrap();
        let mut requests = Vec::new();
        let result = channel
            .prepare(
                |url| {
                    requests.push(url.clone());
                    let body = if url == ENDPOINT {
                        include_str!("latest.json").to_string()
                    } else if url.ends_with(".sig") {
                        // Real signature, wrong installed version.
                        let manifest: Value = serde_json::from_str(include_str!("latest.json")).unwrap();
                        manifest["platforms"][&target]["signature"].as_str().unwrap().to_owned()
                    } else {
                        target.clone()
                    };
                    async move { Ok(tauri::http::Response::new(body).into()) }
                },
                |_| async { true },
            )
            .await;
        assert!(matches!(result, Err(Error::Signature)));
        assert!(requests.contains(&format!(
            "https://github.com/sample/fork/releases/download/autobuild-2.6.65/clash-2.6.65-x64.{kind}.sig"
        )));
    }
}

#[tokio::test]
async fn signed_linux_rollback_is_temporary_and_pinned_to_the_current_release() {
    for target in ["linux-x86_64-deb", "linux-x86_64-rpm"] {
        let channel = Channel::new(&config(), "2.6.129", target).unwrap();
        let manifest: Value = serde_json::from_str(include_str!("latest.json")).unwrap();
        let package = channel
            .download_installed(|url| {
                let asset = &manifest["platforms"][target];
                let body = if url == format!("{}.sig", asset["url"].as_str().unwrap()) {
                    asset["signature"].as_str().unwrap().to_string()
                } else {
                    assert_eq!(url, asset["url"]);
                    target.to_string()
                };
                async move { Ok(tauri::http::Response::new(body).into()) }
            })
            .await
            .unwrap();
        let path = package.path.clone();
        assert_eq!(package.digest.len(), 64);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), target);
        drop(package);
        assert!(!path.exists());
    }
}
