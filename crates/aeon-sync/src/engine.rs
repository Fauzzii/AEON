use std::future::Future;

use aeon_protocol::{
    DEFAULT_PULL_LIMIT, MAX_PUSH_BATCH_SIZE, OperationOutcome, PROTOCOL_VERSION_V0_1, PullResponse,
    PushRequest, PushResponse,
};
use aeon_storage::LocalStore;

use crate::backoff::RetryPolicy;
use crate::error::SyncError;

const MAX_PUSH_BATCH_BYTES: usize = 1_500_000;

/// Abstract network transport so the sync engine can be tested deterministically with fault injection or wired to a real HTTP client.
pub trait SyncTransport: Send + Sync {
    fn push(
        &self,
        req: PushRequest,
    ) -> impl Future<Output = Result<PushResponse, SyncError>> + Send;

    fn pull(
        &self,
        cursor: Option<String>,
        limit: u32,
    ) -> impl Future<Output = Result<PullResponse, SyncError>> + Send;
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SyncReport {
    pub pushed_accepted: usize,
    pub pushed_already_accepted: usize,
    pub pushed_conflicts: usize,
    pub pushed_rejected: usize,
    pub pulled_changes: usize,
    pub retries: u32,
}

pub struct SyncEngine<T: SyncTransport> {
    store: LocalStore,
    transport: T,
    retry_policy: RetryPolicy,
    push_batch_size: usize,
    pull_limit: u32,
}

impl<T: SyncTransport> SyncEngine<T> {
    pub fn new(store: LocalStore, transport: T) -> Self {
        Self {
            store,
            transport,
            retry_policy: RetryPolicy::default(),
            push_batch_size: MAX_PUSH_BATCH_SIZE,
            pull_limit: DEFAULT_PULL_LIMIT,
        }
    }

    pub fn with_retry_policy(mut self, policy: RetryPolicy) -> Self {
        self.retry_policy = policy;
        self
    }

    /// Runs one full bounded push + pull synchronization cycle.
    pub async fn sync_once(&self) -> Result<SyncReport, SyncError> {
        let mut report = SyncReport::default();

        // 1. Push pending outbox batches (at most one op per record per round)
        loop {
            let pending = self
                .store
                .list_pushable_outbox(self.push_batch_size as i64)
                .await?;
            if pending.is_empty() {
                break;
            }

            let mut operations = Vec::with_capacity(pending.len());
            let mut batch_bytes = 0_usize;
            for entry in pending {
                let op_bytes = serde_json::to_vec(&entry.envelope)
                    .map(|b| b.len())
                    .unwrap_or(0)
                    + 1;
                if !operations.is_empty() && batch_bytes + op_bytes > MAX_PUSH_BATCH_BYTES {
                    break;
                }
                batch_bytes += op_bytes;
                operations.push(entry.envelope);
            }

            let req = PushRequest {
                protocol_version: PROTOCOL_VERSION_V0_1.to_owned(),
                operations,
            };

            let (resp, retries) = self.push_with_retry(&req).await?;
            report.retries += retries;

            for outcome in &resp.outcomes {
                match outcome {
                    OperationOutcome::Accepted { .. } => report.pushed_accepted += 1,
                    OperationOutcome::AlreadyAccepted { .. } => report.pushed_already_accepted += 1,
                    OperationOutcome::Conflict { .. } => report.pushed_conflicts += 1,
                    OperationOutcome::Rejected { .. } => report.pushed_rejected += 1,
                }
            }

            self.store.record_push_outcomes(&resp.outcomes).await?;
        }

        // 2. Pull server changes and advance cursor atomically
        loop {
            let cursor = self.store.get_cursor().await?;
            let (page, retries) = self.pull_with_retry(cursor, self.pull_limit).await?;
            report.retries += retries;
            report.pulled_changes += page.changes.len();

            self.store
                .apply_pull_page(&page.changes, &page.next_cursor)
                .await?;

            if !page.has_more {
                break;
            }
        }

        Ok(report)
    }

    async fn push_with_retry(&self, req: &PushRequest) -> Result<(PushResponse, u32), SyncError> {
        let max_attempts = self.retry_policy.max_attempts.max(1);
        let mut last_err = String::new();

        for attempt in 0..max_attempts {
            match self.transport.push(req.clone()).await {
                Ok(resp) => return Ok((resp, attempt)),
                Err(SyncError::TransientTransport(msg)) => {
                    last_err = msg;
                    if attempt + 1 < max_attempts {
                        let delay = self
                            .retry_policy
                            .delay_for_attempt(attempt, u64::from(attempt));
                        tokio::time::sleep(delay).await;
                    }
                }
                Err(other) => return Err(other),
            }
        }

        Err(SyncError::RetriesExhausted {
            attempts: max_attempts,
            last_error: last_err,
        })
    }

    async fn pull_with_retry(
        &self,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<(PullResponse, u32), SyncError> {
        let max_attempts = self.retry_policy.max_attempts.max(1);
        let mut last_err = String::new();

        for attempt in 0..max_attempts {
            match self.transport.pull(cursor.clone(), limit).await {
                Ok(resp) => return Ok((resp, attempt)),
                Err(SyncError::TransientTransport(msg)) => {
                    last_err = msg;
                    if attempt + 1 < max_attempts {
                        let delay = self
                            .retry_policy
                            .delay_for_attempt(attempt, u64::from(attempt));
                        tokio::time::sleep(delay).await;
                    }
                }
                Err(other) => return Err(other),
            }
        }

        Err(SyncError::RetriesExhausted {
            attempts: max_attempts,
            last_error: last_err,
        })
    }
}
