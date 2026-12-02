//! Update channel shared by macOS and Windows.
//!
//! One manifest lists every platform's asset; only the final "install and
//! relaunch" step is platform specific. Signing the manifest with Ed25519 is
//! what stops a hijacked release from being installed.

use serde::Deserialize;

/// Canonical GitHub location for this product.
pub const REPO_SLUG: &str = "feng-jin/panban";

pub fn manifest_url() -> String {
    format!("https://github.com/{REPO_SLUG}/releases/latest/download/updates.json")
}

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub notes: String,
    pub assets: Assets,
    /// Signature over the manifest body without this field.
    #[serde(default)]
    pub signature: String,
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
            },
            "signature": ""
        }"#;
        let manifest: Manifest = serde_json::from_str(json).unwrap();
        assert_eq!(manifest.version, "0.2.0");
        assert_eq!(manifest.assets.macos_arm64.unwrap().size, 10);
        assert!(manifest.assets.macos_x64.is_none());
        assert_eq!(manifest.assets.windows_x64.unwrap().sha256, "bb");
    }

    #[test]
    fn manifest_url_points_at_the_release_asset() {
        assert!(manifest_url().ends_with("/feng-jin/panban/releases/latest/download/updates.json"));
    }
}
