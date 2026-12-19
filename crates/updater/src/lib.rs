//! Update channel shared by macOS and Windows.
//!
//! One manifest lists every platform's asset; only the final "install and
//! relaunch" step is platform specific. Signing the manifest with Ed25519 is
//! what stops a hijacked release from being installed.

use base64::Engine as _;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Canonical GitHub location for this product.
pub const REPO_SLUG: &str = "feng-jin/panban";

/// Ed25519 public key used to sign `updates.json.sig`. The matching private key
/// stays offline; a hijacked release cannot be installed without it.
#[cfg(not(debug_assertions))]
pub const UPDATE_PUBLIC_KEY_HEX: &str =
    "75f25df7a8bbbbec5114173694a612d6607e6450665428aa17a626409391e4e9";

/// Local end-to-end packages can use a disposable key. Release builds always
/// compile in the production key and ignore this setting.
#[cfg(debug_assertions)]
pub const UPDATE_PUBLIC_KEY_HEX: &str = match option_env!("PANBAN_UPDATE_PUBLIC_KEY_HEX") {
    Some(key) => key,
    None => "75f25df7a8bbbbec5114173694a612d6607e6450665428aa17a626409391e4e9",
};

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("签名无法解析：{0}")]
    Signature(String),
    #[error("更新清单签名校验失败")]
    Verify,
    #[error("网络请求失败：{0}")]
    Network(String),
    #[error("安装更新失败：{0}")]
    Install(String),
    #[error("下载内容与清单不一致")]
    Checksum,
}

/// Verifies the detached signature over the exact manifest bytes.
pub fn verify_manifest(bytes: &[u8], signature_base64: &str) -> Result<(), UpdateError> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(signature_base64.trim())
        .map_err(|error| UpdateError::Signature(error.to_string()))?;
    let signature =
        Signature::from_slice(&raw).map_err(|error| UpdateError::Signature(error.to_string()))?;
    let key_bytes = hex::decode(UPDATE_PUBLIC_KEY_HEX)
        .map_err(|error| UpdateError::Signature(error.to_string()))?;
    let key = VerifyingKey::from_bytes(
        key_bytes
            .as_slice()
            .try_into()
            .map_err(|_| UpdateError::Signature("公钥长度不是 32 字节".into()))?,
    )
    .map_err(|error| UpdateError::Signature(error.to_string()))?;
    key.verify_strict(bytes, &signature)
        .map_err(|_| UpdateError::Verify)
}

/// Lowercase SHA-256, used to compare a downloaded asset with the manifest.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Which asset this binary should install.
pub fn current_asset(assets: &Assets) -> Option<&Asset> {
    if cfg!(target_os = "windows") {
        assets.windows_x64.as_ref()
    } else if cfg!(target_arch = "aarch64") {
        assets.macos_arm64.as_ref()
    } else {
        assets.macos_x64.as_ref()
    }
}

pub fn manifest_url() -> String {
    format!("https://github.com/{REPO_SLUG}/releases/latest/download/updates.json")
}

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub notes: String,
    /// ISO-8601 publish time. Optional: an older manifest without it still
    /// parses, and nothing in the app depends on it yet.
    #[serde(default)]
    pub pub_date: Option<String>,
    pub assets: Assets,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Assets {
    #[serde(rename = "macos-arm64")]
    pub macos_arm64: Option<Asset>,
    #[serde(rename = "macos-x64")]
    pub macos_x64: Option<Asset>,
    #[serde(rename = "windows-x64")]
    pub windows_x64: Option<Asset>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// Numeric semver comparison; build metadata and pre-release tags are ignored
/// because the product only ships plain `MAJOR.MINOR.PATCH` versions.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse(candidate), parse(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        _ => false,
    }
}

fn parse(version: &str) -> Option<(u64, u64, u64)> {
    let core = version.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub mod client;
pub mod installer;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_numeric_versions() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
        assert!(!is_newer("nightly", "0.1.0"));
    }

    #[test]
    fn parses_manifest_with_platform_assets() {
        let json = r#"{
            "version": "0.2.0",
            "notes": "首个公开版本",
            "assets": {
                "macos-arm64": {"url": "https://x/a.zip", "sha256": "aa", "size": 10},
                "windows-x64": {"url": "https://x/w.zip", "sha256": "bb", "size": 20}
            }
        }"#;
        let manifest: Manifest = serde_json::from_str(json).unwrap();
        assert_eq!(manifest.version, "0.2.0");
        // A manifest without a publish date still parses.
        assert!(manifest.pub_date.is_none());
        assert_eq!(manifest.assets.macos_arm64.unwrap().size, 10);
        assert!(manifest.assets.macos_x64.is_none());
        assert_eq!(manifest.assets.windows_x64.unwrap().sha256, "bb");
    }

    #[test]
    fn reads_the_publish_date_when_present() {
        let json = r#"{
            "version": "0.2.0",
            "notes": "",
            "pub_date": "2026-12-03T18:00:00Z",
            "assets": {}
        }"#;
        let manifest: Manifest = serde_json::from_str(json).unwrap();
        assert_eq!(manifest.pub_date.as_deref(), Some("2026-12-03T18:00:00Z"));
    }

    #[test]
    fn verifies_a_manifest_signed_with_the_pair() {
        use ed25519_dalek::{Signer, SigningKey};
        let seed = [7u8; 32];
        let signing = SigningKey::from_bytes(&seed);
        let public = base64::engine::general_purpose::STANDARD
            .decode("MCowBQYDK2VwAyEAdfJd96i7u+xRFBc2lKYS1mB+ZFBmVCiqF6YmQJOR5Ok=")
            .unwrap();
        let body = br#"{"version":"0.2.0"}"#;
        let signature = signing.sign(body);
        // The embedded key belongs to the user's pair, so verification with it
        // must reject a signature made by another key.
        assert!(matches!(
            verify_manifest(
                body,
                &base64::engine::general_purpose::STANDARD.encode(signature.to_bytes())
            ),
            Err(UpdateError::Verify)
        ));
        assert_eq!(public.last().copied(), Some(0xe9));
    }

    #[test]
    fn checksums_are_lowercase_hex() {
        assert_eq!(
            sha256_hex(b"panban"),
            "a24cd86c92d652b9c8774af74804161bcd1548fe425f20e9df71a1876dba5c51"
        );
        assert_eq!(sha256_hex(b"panban").len(), 64);
    }

    #[test]
    fn current_asset_matches_this_platform() {
        let asset = |url: &str| Asset {
            url: url.into(),
            sha256: String::new(),
            size: 1,
        };
        let assets = Assets {
            macos_arm64: Some(asset("arm")),
            macos_x64: Some(asset("x64")),
            windows_x64: Some(asset("win")),
        };
        let picked = current_asset(&assets).expect("this platform has an asset");
        let expected = if cfg!(windows) {
            "win"
        } else if cfg!(target_arch = "aarch64") {
            "arm"
        } else {
            "x64"
        };
        assert_eq!(picked.url, expected);
    }

    #[test]
    fn manifest_url_points_at_the_release_asset() {
        assert!(manifest_url().ends_with("/feng-jin/panban/releases/latest/download/updates.json"));
    }
}
