//! Metered GraphQL execution as a GitHub App installation.
//!
//! The installation token stays inside this adapter: it is minted through the
//! shared request budget and attached only by the metered [`ApiClient`]. The
//! adapter never consults the personal client's environment-based endpoint or
//! the REST reply helper. App reads retry a bounded number of transient
//! failures, while a mutation is sent once and a lost response is reported as
//! an uncertain outcome. Diagnostics and transcripts never quote response
//! bodies.

use std::time::Duration;

use graphql_client::GraphQLQuery;
use octocrab::jsonwebtoken::EncodingKey;
use serde::de::DeserializeOwned;

use super::api::{ApiClient, RequestCounts, Secret};
use super::auth::{AuthError, InstallationCredential, LocalKeyProvider, TokenProvider, TokenScope};
use super::budget::{FileBudget, LedgerStore, is_rate_limited};
use super::clock::Clock;
use super::graphql_diagnostics::{
    AppRequestCause, AppRequestError, AppRequestKind, cause_from_api_error, cause_from_status,
    decode_app_response, is_transient_api_error, is_transient_status, is_uncertain_api_error,
};
use super::host_config::HostConfig;
use super::http::HttpPort;
use super::permissions::Permission;
use crate::VkError;
use crate::api::{GraphqlExecutor, Transcript, TranscriptMetadata, write_metadata_transcript};

/// Maximum attempts for one App read operation.
const MAX_READ_ATTEMPTS: usize = 3;
/// Delay before the first App read retry; doubled for the next retry.
const READ_RETRY_BASE_DELAY: Duration = Duration::from_millis(200);

/// Shared host, transport, clock, and ledger state for one App-backed command.
pub(crate) struct AppRuntime<H, C> {
    /// Validated host configuration, including the API origin.
    host: HostConfig,
    /// Signing key for installation-token requests.
    key: EncodingKey,
    /// Transport used for every request.
    http: H,
    /// Per-invocation request counters.
    counts: RequestCounts,
    /// Time source for JWT claims and ledger leases.
    clock: C,
    /// Shared request ledger.
    store: LedgerStore,
}

/// Already validated dependencies for one App runtime.
pub(crate) struct AppRuntimeParts<H, C> {
    /// Validated host configuration.
    pub(crate) host: HostConfig,
    /// Signing key for installation-token requests.
    pub(crate) key: EncodingKey,
    /// Transport used for every request.
    pub(crate) http: H,
    /// Time source for JWT claims and ledger leases.
    pub(crate) clock: C,
    /// Shared request ledger.
    pub(crate) store: LedgerStore,
}

impl<H: HttpPort, C: Clock> AppRuntime<H, C> {
    /// Build a runtime from already validated parts.
    pub(crate) fn new(parts: AppRuntimeParts<H, C>) -> Self {
        Self {
            host: parts.host,
            key: parts.key,
            http: parts.http,
            counts: RequestCounts::default(),
            clock: parts.clock,
            store: parts.store,
        }
    }

    /// Build a budget for one request against the shared ledger.
    fn budget(&self) -> FileBudget<'_, C> {
        FileBudget::new(
            self.store.clone(),
            &self.clock,
            (self.host.api_origin.authority(), &self.host.app_id),
            self.host.reserves,
        )
    }

    /// Mint a token limited to `scope`.
    async fn mint(&self, scope: TokenScope<'_>) -> Result<InstallationCredential, AuthError> {
        let budget = self.budget();
        let api = ApiClient::new(&self.http, &self.host.api_origin, &self.counts, &budget);
        let provider = LocalKeyProvider::new(&self.host.app_id, self.key.clone(), api, &self.clock);
        provider.installation_token(scope).await
    }

    /// Mint a scoped token and return a metered GraphQL client using it.
    ///
    /// # Errors
    ///
    /// Returns [`VkError::AppAuth`] when the App is not installed, cannot grant
    /// the requested permissions, or its key cannot be used.
    pub(crate) async fn graphql(
        &self,
        scope: TokenScope<'_>,
        transcript: Option<Transcript>,
    ) -> Result<AppGraphql<'_, H, C>, VkError> {
        let permissions = scope.permissions;
        let credential = self
            .mint(scope)
            .await
            .map_err(|error| VkError::AppAuth(Box::new(error)))?;
        Ok(AppGraphql {
            runtime: self,
            token: credential.token,
            transcript,
            permissions,
        })
    }
}

/// Whether the operation may safely be retried or has a side effect.
#[derive(Clone, Copy)]
enum AttemptKind {
    /// A read may retry transient failures.
    Read,
    /// A mutation is sent once and its lost response is uncertain.
    Mutation,
}

/// A sanitized failure from one GraphQL attempt.
enum AttemptFailure {
    /// The read may succeed when tried again.
    Retryable(AppRequestCause),
    /// The failure will not improve by repeating the request.
    Fatal(AppRequestCause),
    /// A mutation response was lost or ambiguous.
    Uncertain(AppRequestCause),
}

impl AttemptFailure {
    /// The safe cause to report if no retry recovers.
    const fn cause(&self) -> AppRequestCause {
        match self {
            Self::Retryable(cause) | Self::Fatal(cause) | Self::Uncertain(cause) => *cause,
        }
    }

    /// Whether retrying a read may succeed.
    const fn is_retryable(&self) -> bool {
        matches!(self, Self::Retryable(_))
    }
}

/// A GraphQL executor that authenticates as an App installation and meters
/// every request through the shared budget.
pub(crate) struct AppGraphql<'a, H, C> {
    /// Shared runtime that owns the transport, clock, and ledger.
    runtime: &'a AppRuntime<H, C>,
    /// Installation token for this repository and command.
    token: Secret,
    /// Optional transcript writer for metadata-only entries.
    transcript: Option<Transcript>,
    /// Permissions requested for this operation.
    permissions: &'static [Permission],
}

impl<H: HttpPort, C: Clock> AppGraphql<'_, H, C> {
    /// Build the operation name and JSON payload for `variables`.
    fn encode<Q: GraphQLQuery>(
        &self,
        variables: Q::Variables,
    ) -> Result<(String, serde_json::Value), VkError> {
        let request = Q::build_query(variables);
        let operation = request.operation_name.to_string();
        let payload = serde_json::to_value(&request).map_err(|_| {
            AppRequestError::new(
                operation.clone(),
                AppRequestCause::InvalidRequest,
                self.permissions,
                AppRequestKind::Failed,
            )
            .into_vk()
        })?;
        Ok((operation, payload))
    }

    /// Report a failed operation with no response text.
    fn failed(&self, operation: &str, cause: AppRequestCause) -> VkError {
        AppRequestError::new(
            operation.to_owned(),
            cause,
            self.permissions,
            AppRequestKind::Failed,
        )
        .into_vk()
    }

    /// Report an uncertain mutation outcome and what to check before retrying.
    fn uncertain(&self, operation: &str, cause: AppRequestCause) -> VkError {
        AppRequestError::new(
            operation.to_owned(),
            cause,
            self.permissions,
            AppRequestKind::MutationUncertain,
        )
        .into_vk()
    }

    /// Send one App GraphQL attempt through a fresh budget admission.
    async fn attempt<T: DeserializeOwned>(
        &self,
        payload: &serde_json::Value,
        operation: &str,
        kind: AttemptKind,
    ) -> Result<T, AttemptFailure> {
        let budget = self.runtime.budget();
        let api = ApiClient::new(
            &self.runtime.http,
            &self.runtime.host.api_origin,
            &self.runtime.counts,
            &budget,
        );
        let response = match api.graphql(&self.token, payload).await {
            Ok(response) => response,
            Err(error) => return Err(attempt_api_failure(error, kind)),
        };
        let status = response.status().as_u16();
        write_metadata_transcript(
            self.transcript.as_ref(),
            TranscriptMetadata { operation, status },
        )
        .await;
        if !(200..300).contains(&status) {
            let cause = if is_rate_limited(&response) {
                AppRequestCause::RateLimited
            } else {
                cause_from_status(status)
            };
            return Err(attempt_status_failure(status, cause, kind));
        }
        let body = String::from_utf8_lossy(response.body());
        decode_app_response(&body).map_err(|cause| attempt_decode_failure(cause, kind))
    }

    /// Execute an App read with bounded retries for transient failures.
    async fn read<T: DeserializeOwned>(
        &self,
        payload: &serde_json::Value,
        operation: &str,
    ) -> Result<T, VkError> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let failure = match self
                .attempt::<T>(payload, operation, AttemptKind::Read)
                .await
            {
                Ok(value) => return Ok(value),
                Err(failure) => failure,
            };
            let cause = failure.cause();
            if failure.is_retryable() && attempt < MAX_READ_ATTEMPTS {
                self.runtime.clock.sleep(retry_delay(attempt)).await;
                continue;
            }
            return Err(self.failed(operation, cause));
        }
    }

    /// Execute an App mutation once, reporting a lost response as uncertain.
    async fn mutate<T: DeserializeOwned>(
        &self,
        payload: &serde_json::Value,
        operation: &str,
    ) -> Result<T, VkError> {
        match self
            .attempt::<T>(payload, operation, AttemptKind::Mutation)
            .await
        {
            Ok(value) => Ok(value),
            Err(AttemptFailure::Uncertain(cause)) => Err(self.uncertain(operation, cause)),
            Err(failure) => Err(self.failed(operation, failure.cause())),
        }
    }
}

/// Backoff before the retry following `attempt`.
fn retry_delay(attempt: usize) -> Duration {
    if attempt == 1 {
        READ_RETRY_BASE_DELAY
    } else {
        READ_RETRY_BASE_DELAY.saturating_mul(2)
    }
}

/// Classify a transport or admission failure for the operation kind.
fn attempt_api_failure(error: super::api::ApiError, kind: AttemptKind) -> AttemptFailure {
    let cause = cause_from_api_error(error);
    match kind {
        AttemptKind::Read if is_transient_api_error(&error) => AttemptFailure::Retryable(cause),
        AttemptKind::Mutation if is_uncertain_api_error(&error) => AttemptFailure::Uncertain(cause),
        AttemptKind::Read | AttemptKind::Mutation => AttemptFailure::Fatal(cause),
    }
}

/// Classify a decode failure for the operation kind.
///
/// A mutation whose 2xx response cannot be decoded, or reports only generic
/// GraphQL errors, may already have been applied and is therefore uncertain.
fn attempt_decode_failure(cause: AppRequestCause, kind: AttemptKind) -> AttemptFailure {
    match (kind, cause) {
        (
            AttemptKind::Mutation,
            AppRequestCause::InvalidResponse
            | AppRequestCause::EmptyData
            | AppRequestCause::GraphqlErrors(_),
        ) => AttemptFailure::Uncertain(cause),
        _ => AttemptFailure::Fatal(cause),
    }
}

/// Classify a non-success HTTP status for the operation kind.
fn attempt_status_failure(
    status: u16,
    cause: AppRequestCause,
    kind: AttemptKind,
) -> AttemptFailure {
    match (kind, is_transient_status(status)) {
        (AttemptKind::Read, true) => AttemptFailure::Retryable(cause),
        (AttemptKind::Mutation, true) => AttemptFailure::Uncertain(cause),
        _ => AttemptFailure::Fatal(cause),
    }
}

impl<H: HttpPort, C: Clock> GraphqlExecutor for AppGraphql<'_, H, C> {
    async fn run_operation_as<Q, T>(&self, variables: Q::Variables) -> Result<T, VkError>
    where
        Q: GraphQLQuery,
        T: DeserializeOwned,
    {
        let (operation, payload) = self.encode::<Q>(variables)?;
        self.read(&payload, &operation).await
    }

    async fn run_mutation_as<Q, T>(&self, variables: Q::Variables) -> Result<T, VkError>
    where
        Q: GraphQLQuery,
        T: DeserializeOwned,
    {
        let (operation, payload) = self.encode::<Q>(variables)?;
        self.mutate(&payload, &operation).await
    }

    fn mutation_unconfirmed(&self, operation: &'static str) -> VkError {
        self.uncertain(operation, AppRequestCause::EmptyData)
    }
}

#[cfg(test)]
#[path = "graphql_tests.rs"]
mod tests;
