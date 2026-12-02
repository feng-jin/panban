use std::sync::Arc;
use std::time::{Duration, Instant};

use encoding_rs::GB18030;
use serde_json::Value;

use crate::errors::SinaError;

pub const BASE_QUOTE: &str = "https://hq.sinajs.cn";
pub const BASE_KLINE: &str =
    "https://quotes.sina.cn/cn/api/openapi.php/CN_MarketDataService.getKLineData";
pub const BASE_SEARCH: &str = "https://suggest3.sinajs.cn/suggest/";

/// Sina serves the snapshot endpoint only to clients that look like its own
/// web pages; without the Referer it answers 403.
const REFERER: &str = "https://finance.sina.com.cn/";
const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
     AppleWebKit/605.1.15 (KHTML, like Gecko)";

const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const MIN_REQUEST_INTERVAL: Duration = Duration::from_millis(120);
const MAX_ATTEMPTS: u32 = 3;

struct Inner {
    http: reqwest::Client,
    runtime: tokio::runtime::Runtime,
    last_request: tokio::sync::Mutex<Instant>,
}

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
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|error| SinaError::Network(format!("HTTP 客户端初始化失败：{error}")))?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("panban-sina")
            .enable_all()
            .build()
            .map_err(|error| SinaError::Network(format!("异步运行时初始化失败：{error}")))?;
        Ok(Self {
            inner: Arc::new(Inner {
                http,
                runtime,
                last_request: tokio::sync::Mutex::new(Instant::now() - MIN_REQUEST_INTERVAL),
            }),
        })
    }

    /// Runs a request on the client's Tokio runtime; GPUI's executor is not a
    /// Tokio reactor.
    pub(crate) async fn spawn<F, T>(&self, future: F) -> Result<T, SinaError>
    where
        F: std::future::Future<Output = Result<T, SinaError>> + Send + 'static,
        T: Send + 'static,
    {
        self.inner
            .runtime
            .spawn(future)
            .await
            .map_err(|error| SinaError::Network(format!("请求任务失败：{error}")))?
    }

    async fn throttle(&self) {
        let mut last = self.inner.last_request.lock().await;
        let elapsed = last.elapsed();
        if elapsed < MIN_REQUEST_INTERVAL {
            tokio::time::sleep(MIN_REQUEST_INTERVAL - elapsed).await;
        }
        *last = Instant::now();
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
        let mut attempt = 0;
        loop {
            self.throttle().await;
            let response = self
                .inner
                .http
                .get(url)
                .header("Referer", REFERER)
                .send()
                .await;

            match response {
                Ok(response) => {
                    let status = response.status();
                    if status.is_success() {
                        return response
                            .bytes()
                            .await
                            .map(|bytes| bytes.to_vec())
                            .map_err(|error| SinaError::Network(error.to_string()));
                    }
                    let code = status.as_u16();
                    let retryable = code == 403 || code == 429 || status.is_server_error();
                    if retryable && attempt + 1 < MAX_ATTEMPTS {
                        attempt += 1;
                        tokio::time::sleep(backoff(attempt)).await;
                        continue;
                    }
                    return Err(SinaError::Http(code));
                }
                Err(error) => {
                    let retryable = error.is_timeout() || error.is_connect();
                    if retryable && attempt + 1 < MAX_ATTEMPTS {
                        attempt += 1;
                        tokio::time::sleep(backoff(attempt)).await;
                        continue;
                    }
                    return Err(SinaError::Network(error.to_string()));
                }
            }
        }
    }
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(300 * u64::from(attempt).max(1).pow(2))
}
