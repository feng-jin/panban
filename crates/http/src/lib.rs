//! One HTTP stack for PanBan's data providers.
//!
//! Both providers talk to public, unauthenticated endpoints and need the same
//! three things: a shared runtime (GPUI's executor is not a Tokio reactor), a
//! minimum gap between requests so a 3 s refresh cannot burst, and a bounded
//! retry for the transient answers those edges give. Keeping one copy here means
//! the two providers cannot drift on timeouts, backoff or TLS.

use std::future::Future;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;
use thiserror::Error;
use tracing::error;

/// Minimum gap between two outbound requests.
pub const MIN_REQUEST_INTERVAL: Duration = Duration::from_millis(120);
const MAX_ATTEMPTS: u32 = 3;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Debug, Error)]
pub enum HttpError {
    #[error("网络请求失败：{0}")]
    Network(String),
    #[error("行情接口返回 HTTP {0}")]
    Http(u16),
    #[error("响应不是有效 JSON：{0}")]
    Decode(String),
    #[error("请求任务失败：{0}")]
    Task(String),
}

pub type HttpResult<T> = Result<T, HttpError>;

struct Inner {
    http: reqwest::Client,
    last_request: tokio::sync::Mutex<Instant>,
}

/// A throttled, retrying client. Cloning is cheap and shares the throttle.
#[derive(Clone)]
pub struct HttpClient {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpClient").finish_non_exhaustive()
    }
}

impl HttpClient {
    pub fn new(user_agent: &str) -> HttpResult<Self> {
        let http = reqwest::Client::builder()
            .user_agent(user_agent)
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|error| HttpError::Network(format!("HTTP 客户端初始化失败：{error}")))?;
        Ok(Self {
            inner: Arc::new(Inner {
                http,
                last_request: tokio::sync::Mutex::new(Instant::now() - MIN_REQUEST_INTERVAL),
            }),
        })
    }

    /// Runs a future on the shared runtime and awaits its result.
    ///
    /// Generic over the provider's own error so callers keep their error type;
    /// joining the task and a missing runtime both come back through
    /// `From<HttpError>`.
    pub async fn spawn<F, T, E>(&self, future: F) -> Result<T, E>
    where
        F: Future<Output = Result<T, E>> + Send + 'static,
        T: Send + 'static,
        E: From<HttpError> + Send + 'static,
    {
        let runtime = runtime()
            .ok_or_else(|| HttpError::Task("HTTP 运行时不可用".into()))
            .map_err(E::from)?;
        runtime
            .spawn(future)
            .await
            .map_err(|error| HttpError::Task(format!("请求任务失败：{error}")))
            .map_err(E::from)?
    }

    /// GETs a JSON document with throttling and a bounded retry policy.
    pub async fn get_json(&self, url: &str, params: &[(&str, String)]) -> HttpResult<Value> {
        let response = self.send(|| self.inner.http.get(url).query(params)).await?;
        response
            .json::<Value>()
            .await
            .map_err(|error| HttpError::Decode(format!("响应不是有效 JSON：{error}")))
    }

    /// GETs raw bytes with extra headers (the Sina snapshot needs a Referer).
    pub async fn get_bytes(&self, url: &str, headers: &[(&str, &str)]) -> HttpResult<Vec<u8>> {
        let response = self
            .send(|| {
                let mut request = self.inner.http.get(url);
                for (name, value) in headers {
                    request = request.header(*name, *value);
                }
                request
            })
            .await?;
        response
            .bytes()
            .await
            .map(|bytes| bytes.to_vec())
            .map_err(|error| HttpError::Network(error.to_string()))
    }

    async fn send(
        &self,
        build: impl Fn() -> reqwest::RequestBuilder,
    ) -> HttpResult<reqwest::Response> {
        let mut attempt = 0;
        loop {
            self.throttle().await;
            match build().send().await {
                Ok(response) => {
                    let status = response.status();
                    if status.is_success() {
                        return Ok(response);
                    }
                    let code = status.as_u16();
                    // 403/429/5xx can be transient edge throttling; a 404 will
                    // not get better by retrying.
                    let retryable = code == 429 || code == 403 || status.is_server_error();
                    if retryable && attempt + 1 < MAX_ATTEMPTS {
                        attempt += 1;
                        tokio::time::sleep(backoff(attempt)).await;
                        continue;
                    }
                    return Err(HttpError::Http(code));
                }
                Err(error) => {
                    let retryable = error.is_timeout() || error.is_connect();
                    if retryable && attempt + 1 < MAX_ATTEMPTS {
                        attempt += 1;
                        tokio::time::sleep(backoff(attempt)).await;
                        continue;
                    }
                    return Err(HttpError::Network(error.to_string()));
                }
            }
        }
    }

    async fn throttle(&self) {
        let mut last = self.inner.last_request.lock().await;
        let elapsed = last.elapsed();
        if elapsed < MIN_REQUEST_INTERVAL {
            tokio::time::sleep(MIN_REQUEST_INTERVAL - elapsed).await;
        }
        *last = Instant::now();
    }
}

/// The process-wide runtime. Two worker threads carry every provider request;
/// a provider that is swapped out at runtime no longer takes its own threads
/// with it.
fn runtime() -> Option<&'static tokio::runtime::Runtime> {
    static RUNTIME: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("panban-http")
                .enable_all()
                .build()
                .map_err(|error| {
                    error!(%error, "failed to start the HTTP runtime");
                    error
                })
                .ok()
        })
        .as_ref()
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(300 * u64::from(attempt).max(1).pow(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_but_stays_bounded() {
        assert_eq!(backoff(1), Duration::from_millis(300));
        assert_eq!(backoff(2), Duration::from_millis(1200));
        assert!(backoff(3) <= Duration::from_secs(3));
    }

    #[test]
    fn a_client_can_be_created_and_cloned() {
        let client = HttpClient::new("PanBan/test").expect("client");
        let clone = client.clone();
        drop(client);
        // The throttle lives behind the shared Arc, so the clone still works.
        assert!(format!("{clone:?}").contains("HttpClient"));
    }

    #[test]
    fn errors_keep_the_user_facing_message() {
        assert_eq!(HttpError::Http(429).to_string(), "行情接口返回 HTTP 429");
        assert_eq!(
            HttpError::Network("boom".into()).to_string(),
            "网络请求失败：boom"
        );
    }
}
