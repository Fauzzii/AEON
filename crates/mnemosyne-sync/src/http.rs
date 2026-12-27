use std::time::Duration;

use mnemosyne_protocol::{ErrorCode, PullResponse, PushRequest, PushResponse};
use reqwest::StatusCode;
use serde::Deserialize;

use crate::engine::SyncTransport;
use crate::error::SyncError;

#[derive(Debug, Deserialize)]
struct ApiErrorBody {
    code: Option<ErrorCode>,
    message: Option<String>,
}

#[derive(Debug, Clone)]
pub struct HttpSyncTransport {
    client: reqwest::Client,
    base_url: String,
    token: String,
}

impl HttpSyncTransport {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .expect("build reqwest client");

        Self {
            client,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            token: token.into(),
        }
    }

    async fn classify_error_response(resp: reqwest::Response) -> SyncError {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();

        if status == StatusCode::REQUEST_TIMEOUT
            || status == StatusCode::TOO_MANY_REQUESTS
            || status.is_server_error()
        {
            return SyncError::TransientTransport(format!("HTTP {status}: {text}"));
        }

        let parsed = serde_json::from_str::<ApiErrorBody>(&text).ok();
        let code = parsed.as_ref().and_then(|b| b.code);
        let message = parsed
            .and_then(|b| b.message)
            .unwrap_or_else(|| format!("HTTP {status}: {text}"));

        SyncError::PermanentTransport { code, message }
    }
}

impl SyncTransport for HttpSyncTransport {
    async fn push(&self, req: PushRequest) -> Result<PushResponse, SyncError> {
        let url = format!("{}/v1/sync/push", self.base_url);
        let resp = self
            .client
            .post(&url)
            .bearer_auth(&self.token)
            .json(&req)
            .send()
            .await
            .map_err(|e| SyncError::TransientTransport(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(Self::classify_error_response(resp).await);
        }

        resp.json::<PushResponse>()
            .await
            .map_err(|e| SyncError::TransientTransport(format!("invalid push response JSON: {e}")))
    }

    async fn pull(&self, cursor: Option<String>, limit: u32) -> Result<PullResponse, SyncError> {
        let url = format!("{}/v1/sync/pull", self.base_url);
        let mut query = vec![("limit", limit.to_string())];
        if let Some(c) = cursor {
            query.push(("cursor", c));
        }

        let resp = self
            .client
            .get(&url)
            .bearer_auth(&self.token)
            .query(&query)
            .send()
            .await
            .map_err(|e| SyncError::TransientTransport(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(Self::classify_error_response(resp).await);
        }

        resp.json::<PullResponse>()
            .await
            .map_err(|e| SyncError::TransientTransport(format!("invalid pull response JSON: {e}")))
    }
}
