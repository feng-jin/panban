use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::errors::EastmoneyError;
use panban_core::SearchHit;
use panban_http::{HttpClient, HttpError};

pub const BASE_PUSH: &str = "https://push2.eastmoney.com";
pub const BASE_HIST: &str = "https://push2his.eastmoney.com";
pub const BASE_SEARCH: &str = "https://searchapi.eastmoney.com";

/// A desktop browser UA keeps the public endpoints from rejecting the request
/// as an unknown client. Not a secret, and no cookies or credentials are sent.
const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
     AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const SEARCH_CACHE_TTL: Duration = Duration::from_secs(600);

struct Inner {
    http: HttpClient,
    search_cache: Mutex<HashMap<String, (Instant, Vec<SearchHit>)>>,
}

/// Async client for Eastmoney's public quote endpoints.
///
/// Transport (runtime, throttle, retry, TLS) lives in `panban-http`, so both
/// providers behave identically under load and cannot drift apart.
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
        let http = HttpClient::new(USER_AGENT)?;
        Ok(Self {
            inner: Arc::new(Inner {
                http,
                search_cache: Mutex::new(HashMap::new()),
            }),
        })
    }

    /// Runs a request future on the shared runtime and awaits its result.
    pub(crate) async fn spawn<F, T>(&self, future: F) -> Result<T, EastmoneyError>
    where
        F: std::future::Future<Output = Result<T, EastmoneyError>> + Send + 'static,
        T: Send + 'static,
    {
        self.inner.http.spawn(future).await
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

    pub(crate) async fn get_json(
        &self,
        url: &str,
        params: &[(&str, String)],
    ) -> Result<Value, EastmoneyError> {
        Ok(self.inner.http.get_json(url, params).await?)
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

impl From<HttpError> for EastmoneyError {
    fn from(error: HttpError) -> Self {
        match error {
            HttpError::Network(message) | HttpError::Task(message) => {
                EastmoneyError::Network(message)
            }
            HttpError::Http(status) => EastmoneyError::Http(status),
            HttpError::Decode(message) => EastmoneyError::Decode(message),
        }
    }
}
