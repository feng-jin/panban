use std::sync::Arc;

use encoding_rs::GB18030;
use serde_json::Value;

use crate::errors::SinaError;
use panban_http::{HttpClient, HttpError};

pub const BASE_QUOTE: &str = "https://hq.sinajs.cn";
pub const BASE_KLINE: &str =
    "https://quotes.sina.cn/cn/api/openapi.php/CN_MarketDataService.getKLineData";
pub const BASE_SEARCH: &str = "https://suggest3.sinajs.cn/suggest/";

/// Sina serves the snapshot endpoint only to clients that look like its own
/// web pages; without the Referer it answers 403.
const REFERER: &str = "https://finance.sina.com.cn/";
const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
     AppleWebKit/605.1.15 (KHTML, like Gecko)";

struct Inner {
    http: HttpClient,
}

/// Async client for Sina's public quote endpoints.
///
/// Transport (runtime, throttle, retry, TLS) lives in `panban-http`; only the
/// encoding rules are Sina's own.
#[derive(Clone)]
pub struct SinaClient {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for SinaClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SinaClient").finish_non_exhaustive()
    }
}

impl SinaClient {
    pub fn new() -> Result<Self, SinaError> {
        let http = HttpClient::new(USER_AGENT)?;
        Ok(Self {
            inner: Arc::new(Inner { http }),
        })
    }

    /// Runs a request on the shared runtime; GPUI's executor is not a Tokio
    /// reactor.
    pub(crate) async fn spawn<F, T>(&self, future: F) -> Result<T, SinaError>
    where
        F: std::future::Future<Output = Result<T, SinaError>> + Send + 'static,
        T: Send + 'static,
    {
        self.inner.http.spawn(future).await
    }

    pub(crate) async fn get_text(&self, url: &str) -> Result<String, SinaError> {
        let bytes = self.get_bytes(url).await?;
        let (text, _, _) = GB18030.decode(&bytes);
        Ok(text.into_owned())
    }

    pub(crate) async fn get_json(&self, url: &str) -> Result<Value, SinaError> {
        let bytes = self.get_bytes(url).await?;
        // The K-line endpoint is UTF-8; only the legacy snapshot/search text is
        // GB18030. Try UTF-8 first so Chinese names are not mangled.
        let text = match String::from_utf8(bytes.clone()) {
            Ok(text) => text,
            Err(_) => GB18030.decode(&bytes).0.into_owned(),
        };
        serde_json::from_str(&text)
            .map_err(|error| SinaError::Decode(format!("响应不是有效 JSON：{error}")))
    }

    async fn get_bytes(&self, url: &str) -> Result<Vec<u8>, SinaError> {
        Ok(self
            .inner
            .http
            .get_bytes(url, &[("Referer", REFERER)])
            .await?)
    }
}

impl From<HttpError> for SinaError {
    fn from(error: HttpError) -> Self {
        match error {
            HttpError::Network(message) | HttpError::Task(message) => SinaError::Network(message),
            HttpError::Http(status) => SinaError::Http(status),
            HttpError::Decode(message) => SinaError::Decode(message),
        }
    }
}
