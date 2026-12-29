//! One HTTP stack for PanBan's data providers.
//!
//! Both providers talk to public, unauthenticated endpoints and need the same
//! minimum request gap and bounded retry policy. They run on the daemon's Tokio
//! runtime and share timeout, backoff and TLS behavior through this client.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use thiserror::Error;

/// Minimum gap between two outbound requests.
pub const MIN_REQUEST_INTERVAL: Duration = Duration::from_millis(120);
const MAX_ATTEMPTS: u32 = 3;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
/// A public endpoint should never be able to make the daemon allocate an
/// unbounded response. 8 MiB is far above the largest chart or search reply.
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// A `Retry-After` longer than this is not worth blocking a quote poll for;
/// the caller can show a delayed feed and retry on its own schedule.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(10);

#[derive(Debug, Error)]
pub enum HttpError {
    #[error("网络请求失败：{0}")]
    Network(String),
    #[error("行情接口返回 HTTP {0}")]
    Http(u16),
    #[error("响应不是有效 JSON：{0}")]
    Decode(String),
}

pub type HttpResult<T> = Result<T, HttpError>;

struct Inner {
    http: reqwest::Client,
    interval: Duration,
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
        Self::with_min_interval(user_agent, MIN_REQUEST_INTERVAL)
    }

    /// Creates a client with a source-specific request gap. Eastmoney's public
    /// endpoints are much more sensitive to bursts than Sina's.
    pub fn with_min_interval(user_agent: &str, interval: Duration) -> HttpResult<Self> {
        let http = reqwest::Client::builder()
            .user_agent(user_agent)
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|error| HttpError::Network(format!("HTTP 客户端初始化失败：{error}")))?;
        Ok(Self {
            inner: Arc::new(Inner {
                http,
                interval,
                last_request: tokio::sync::Mutex::new(Instant::now() - interval),
            }),
        })
    }

    /// GETs a JSON document with throttling and a bounded retry policy.
    pub async fn get_json(&self, url: &str, params: &[(&str, String)]) -> HttpResult<Value> {
        let response = self.send(|| self.inner.http.get(url).query(params)).await?;
        let bytes = read_body_limited(response, MAX_RESPONSE_BYTES).await?;
        serde_json::from_slice(&bytes)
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
        read_body_limited(response, MAX_RESPONSE_BYTES).await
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
                    // 403 is deliberately not retried: on these public
                    // endpoints it means the edge has blocked us, and retrying
                    // immediately only deepens the block. 429 and 5xx can be
                    // transient, but honour Retry-After when present.
                    let retryable = code == 429 || status.is_server_error();
                    if retryable && attempt + 1 < MAX_ATTEMPTS {
                        attempt += 1;
                        match retry_after(response.headers()) {
                            Some(delay) if delay <= MAX_RETRY_AFTER => {
                                tokio::time::sleep(delay).await;
                            }
                            Some(_) => return Err(HttpError::Http(code)),
                            None => tokio::time::sleep(backoff(attempt)).await,
                        }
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
        if elapsed < self.inner.interval {
            tokio::time::sleep(self.inner.interval - elapsed).await;
        }
        *last = Instant::now();
    }
}

/// Reads a response body with a hard byte limit, so a broken or hostile
/// endpoint cannot grow the daemon's heap without bound.
async fn read_body_limited(mut response: reqwest::Response, limit: usize) -> HttpResult<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(HttpError::Decode(format!("响应超过 {limit} 字节上限")));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| HttpError::Network(error.to_string()))?
    {
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(HttpError::Decode(format!("响应超过 {limit} 字节上限")));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    let seconds: u64 = value.parse().ok()?;
    Some(Duration::from_secs(seconds.max(1)))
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

    #[tokio::test]
    async fn cloned_clients_share_the_request_throttle() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/quote", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request).await.unwrap();
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
            }
        });
        let client = HttpClient::new("PanBan/test").unwrap();
        let clone = client.clone();
        let started = Arc::new(std::sync::Mutex::new(Vec::new()));
        let first_started = started.clone();
        let second_started = started.clone();
        let (first, second) = tokio::join!(
            client.send(|| {
                first_started.lock().unwrap().push(Instant::now());
                client.inner.http.get(&url)
            }),
            clone.send(|| {
                second_started.lock().unwrap().push(Instant::now());
                clone.inner.http.get(&url)
            }),
        );
        first.unwrap();
        second.unwrap();
        server.await.unwrap();
        let mut started = started.lock().unwrap();
        started.sort();
        assert_eq!(started.len(), 2);
        assert!(started[1].duration_since(started[0]) >= MIN_REQUEST_INTERVAL);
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
