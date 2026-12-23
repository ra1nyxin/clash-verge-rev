use anyhow::{Context as _, Result, ensure};
use sha2::{Digest as _, Sha256};

pub struct StableRelease {
    pub version: String,
    pub url: String,
    digest: String,
}

impl StableRelease {
    pub fn parse(body: &serde_json::Value, asset: &str, extension: &str) -> Result<Self> {
        let version = body["tag_name"].as_str().context("missing Stable release version")?;
        let valid = version.strip_prefix('v').is_some_and(|value| {
            value.split('.').count() == 3
                && value
                    .split('.')
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        });
        ensure!(
            valid && version.len() <= 64 && body["draft"] == false && body["prerelease"] == false,
            "expected an official Mihomo Stable release"
        );
        let name = format!("{asset}-{version}.{extension}");
        let digest = body["assets"]
            .as_array()
            .and_then(|assets| assets.iter().find(|entry| entry["name"] == name))
            .and_then(|entry| entry["digest"].as_str())
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .filter(|digest| digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
            .with_context(|| format!("missing SHA-256 digest for {name}"))?;
        Ok(Self {
            version: version.into(),
            url: format!("https://github.com/MetaCubeX/mihomo/releases/download/{version}/{name}"),
            digest: digest.into(),
        })
    }

    pub fn verify(&self, package: &[u8]) -> Result<()> {
        use std::fmt::Write as _;
        let mut actual = String::with_capacity(64);
        for byte in Sha256::digest(package) {
            write!(actual, "{byte:02x}")?;
        }
        ensure!(actual == self.digest, "Mihomo Stable archive digest mismatch");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pinned_stable_archive_can_be_used_for_upgrade() -> anyhow::Result<()> {
        let release = serde_json::json!({
            "tag_name":"v1.19.35", "prerelease":false, "draft":false,
            "assets":[{
                "name":"mihomo-windows-amd64-v2-v1.19.35.zip",
                "digest":"sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
            }]
        });
        let parse = |body: &serde_json::Value| StableRelease::parse(body, "mihomo-windows-amd64-v2", "zip");
        let stable = parse(&release)?;
        assert_eq!(
            stable.url,
            "https://github.com/MetaCubeX/mihomo/releases/download/v1.19.35/mihomo-windows-amd64-v2-v1.19.35.zip"
        );
        stable.verify(b"abc")?;
        assert!(stable.verify(b"abd").is_err());
        assert!(StableRelease::parse(&release, "mihomo-windows-arm64", "zip").is_err());
        for (key, value) in [
            ("tag_name", serde_json::json!("alpha-123456")),
            ("prerelease", true.into()),
            ("draft", true.into()),
            ("assets", serde_json::json!([])),
        ] {
            let mut changed = release.clone();
            changed[key] = value;
            assert!(parse(&changed).is_err());
        }
        Ok(())
    }
}
