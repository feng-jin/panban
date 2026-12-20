//! Blocking fetch of the update manifest, its signature and the asset bytes.
//!
//! Kept synchronous and dependency-light: the UI runs the check on a background
//! task and only posts the outcome back to the main thread.

use crate::{
    Asset, Manifest, UpdateError, current_asset, manifest_url, sha256_hex, verify_manifest,
};

#[derive(Debug)]
pub enum CheckOutcome {
    UpToDate,
    Available(Box<Available>),
}

#[derive(Debug)]
pub struct Available {
    pub manifest: Manifest,
    pub asset: Asset,
}

pub struct UpdateClient {
    http: reqwest::blocking::Client,
    manifest_url: String,
}

impl UpdateClient {
    pub fn new() -> Result<Self, UpdateError> {
        let http = reqwest::blocking::Client::builder()
            .user_agent(concat!("PanBan/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|error| UpdateError::Network(error.to_string()))?;
        #[cfg(debug_assertions)]
        let manifest_url = match std::env::var("PANBAN_UPDATE_MANIFEST_URL") {
            Ok(url) => url,
            Err(std::env::VarError::NotPresent) => manifest_url(),
            Err(error) => {
                return Err(UpdateError::Network(format!(
                    "PANBAN_UPDATE_MANIFEST_URL 无法读取：{error}"
                )));
            }
        };
        #[cfg(not(debug_assertions))]
        let manifest_url = manifest_url();
        Ok(Self { http, manifest_url })
    }

    pub fn check(&self, current_version: &str) -> Result<CheckOutcome, UpdateError> {
        let body = self.get_bytes(&self.manifest_url)?;
        let signature_url = format!("{}.sig", self.manifest_url);
        let signature = String::from_utf8(self.get_bytes(&signature_url)?)
            .map_err(|error| UpdateError::Signature(error.to_string()))?;
        verify_manifest(&body, &signature)?;

        let manifest: Manifest = serde_json::from_slice(&body)
            .map_err(|error| UpdateError::Signature(format!("清单格式错误：{error}")))?;
        if !crate::is_newer(&manifest.version, current_version)? {
            return Ok(CheckOutcome::UpToDate);
        }
        let asset = current_asset(&manifest.assets)
            .cloned()
            .ok_or_else(|| UpdateError::Network("该平台没有可用的更新包".into()))?;
        Ok(CheckOutcome::Available(Box::new(Available {
            manifest,
            asset,
        })))
    }

    /// Downloads an asset and refuses it unless the hash matches the manifest.
    pub fn download(&self, asset: &Asset) -> Result<Vec<u8>, UpdateError> {
        let bytes = self.get_bytes(&asset.url)?;
        if bytes.len() as u64 != asset.size {
            return Err(UpdateError::Checksum);
        }
        if !sha256_hex(&bytes).eq_ignore_ascii_case(asset.sha256.trim()) {
            return Err(UpdateError::Checksum);
        }
        Ok(bytes)
    }

    fn get_bytes(&self, url: &str) -> Result<Vec<u8>, UpdateError> {
        let response = self
            .http
            .get(url)
            .send()
            .map_err(|error| UpdateError::Network(error.to_string()))?;
        if !response.status().is_success() {
            return Err(UpdateError::Network(format!(
                "{url} 返回 HTTP {}",
                response.status()
            )));
        }
        response
            .bytes()
            .map(|bytes| bytes.to_vec())
            .map_err(|error| UpdateError::Network(error.to_string()))
    }
}

#[cfg(all(test, not(debug_assertions)))]
mod tests {
    #[test]
    fn production_configuration_ignores_test_overrides() {
        assert_eq!(
            crate::UPDATE_PUBLIC_KEY_HEX,
            "75f25df7a8bbbbec5114173694a612d6607e6450665428aa17a626409391e4e9"
        );
        let client = super::UpdateClient::new().unwrap();
        assert_eq!(client.manifest_url, crate::manifest_url());
    }
}
