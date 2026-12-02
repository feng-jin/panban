use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::errors::EastmoneyError;
use panban_core::SearchHit;

pub const BASE_PUSH: &str = "https://push2.eastmoney.com";
pub const BASE_HIST: &str = "https://push2his.eastmoney.com";
pub const BASE_SEARCH: &str = "https://searchapi.eastmoney.com";

/// A desktop browser UA keeps the public endpoints from rejecting the request
/// as an unknown client. Not a secret, and no cookies or credentials are sent.
const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
     AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
/// Minimum gap between two outbound requests; the public endpoints are not an
/// SLA-backed API and a desktop widget has no reason to burst.
const MIN_REQUEST_INTERVAL: Duration = Duration::from_millis(120);
const MAX_ATTEMPTS: u32 = 3;
const SEARCH_CACHE_TTL: Duration = Duration::from_secs(600);

struct Inner {
    http: reqwest::Client,
    runtime: tokio::runtime::Runtime,
    last_request: tokio::sync::Mutex<Instant>,
    search_cache: Mutex<HashMap<String, (Instant, Vec<SearchHit>)>>,
}

/// Async client for Eastmoney's public quote endpoints.
///
/// Owns a small Tokio runtime: GPUI's executor is not a Tokio reactor, so every
/// request is spawned onto this runtime and awaited from the UI's async task.
#[derive(Clone)]
pub struct EastmoneyClient {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for EastmoneyClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EastmoneyClient").finish_non_exhaustive()
    }
}

impl EastmoneyClient {
    pub fn new() -> Result<Self, EastmoneyError> {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|error| EastmoneyError::Network(format!("HTTP 客户端初始化失败：{error}")))?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("panban-quotes")
            .enable_all()
            .build()
            .map_err(|error| EastmoneyError::Network(format!("异步运行时初始化失败：{error}")))?;

        Ok(Self {
            inner: Arc::new(Inner {
                http,
                runtime,
                last_request: tokio::sync::Mutex::new(Instant::now() - MIN_REQUEST_INTERVAL),
                search_cache: Mutex::new(HashMap::new()),
            }),
        })
    }

    /// Runs a request future on the client's runtime and awaits its result.
    pub(crate) async fn spawn<F, T>(&self, future: F) -> Result<T, EastmoneyError>
    where
        F: std::future::Future<Output = Result<T, EastmoneyError>> + Send + 'static,
        T: Send + 'static,
    {
        self.inner
            .runtime
            .spawn(future)
            .await
            .map_err(|error| EastmoneyError::Network(format!("请求任务失败：{error}")))?
    }

    async fn throttle(&self) {
        let mut last = self.inner.last_request.lock().await;
        let elapsed = last.elapsed();
        if elapsed < MIN_REQUEST_INTERVAL {
            tokio::time::sleep(MIN_REQUEST_INTERVAL - elapsed).await;
        }
        *last = Instant::now();
    }

    /// Diagnostic escape hatch used by contract tests: returns the raw JSON of
    /// any Eastmoney endpoint through the same HTTP stack as the app. Not used
    /// by the UI.
    pub async fn get_json_public(
        &self,
        url: &str,
        params: &[(&str, String)],
    ) -> Result<Value, EastmoneyError> {
        let client = self.clone();
        let url = url.to_owned();
        let params: Vec<(String, String)> = params
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect();
        self.spawn(async move {
            let borrowed: Vec<(&str, String)> = params
                .iter()
                .map(|(key, value)| (key.as_str(), value.clone()))
                .collect();
            client.get_json(&url, &borrowed).await
        })
        .await
    }

    /// GETs a JSON document with throttling and a bounded retry policy.
    pub(crate) async fn get_json(
        &self,
        url: &str,
        params: &[(&str, String)],
    ) -> Result<Value, EastmoneyError> {
        let mut attempt = 0;
        loop {
            self.throttle().await;
            let response = self.inner.http.get(url).query(params).send().await;

            match response {
                Ok(response) => {
                    let status = response.status();
                    if status.is_success() {
                        return response.json::<Value>().await.map_err(|error| {
                            EastmoneyError::Decode(format!("响应不是有效 JSON：{error}"))
                        });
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
                    return Err(EastmoneyError::Http(code));
                }
                Err(error) => {
                    let retryable = error.is_timeout() || error.is_connect();
                    if retryable && attempt + 1 < MAX_ATTEMPTS {
                        attempt += 1;
                        tokio::time::sleep(backoff(attempt)).await;
                        continue;
                    }
                    return Err(EastmoneyError::Network(error.to_string()));
                }
            }
        }
    }

    pub(crate) fn cached_search(&self, query: &str) -> Option<Vec<SearchHit>> {
        let cache = self.inner.search_cache.lock().ok()?;
        let (stored_at, hits) = cache.get(query)?;
        (stored_at.elapsed() < SEARCH_CACHE_TTL).then(|| hits.clone())
    }

    pub(crate) fn store_search(&self, query: &str, hits: &[SearchHit]) {
        if let Ok(mut cache) = self.inner.search_cache.lock() {
            if cache.len() > 64 {
                cache.clear();
            }
            cache.insert(query.to_owned(), (Instant::now(), hits.to_vec()));
        }
    }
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
}
