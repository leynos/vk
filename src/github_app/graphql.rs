//! Metered GraphQL execution as a GitHub App installation.
//!
//! The installation token stays inside this adapter: it is minted through the
//! shared request budget and attached only by the metered [`ApiClient`]. The
//! adapter never consults the personal client's environment-based endpoint or
//! the REST reply helper.

use graphql_client::GraphQLQuery;
use octocrab::jsonwebtoken::EncodingKey;
use serde::de::DeserializeOwned;

use super::api::{ApiClient, RequestCounts, Secret};
use super::auth::{AuthError, InstallationCredential, LocalKeyProvider, TokenProvider, TokenScope};
use super::budget::{FileBudget, LedgerStore};
use super::clock::Clock;
use super::host_config::HostConfig;
use super::http::HttpPort;
use crate::VkError;
use crate::api::{
    GraphqlExecutor, Transcript, TranscriptEntry, decode_graphql_response, non_success_error,
    write_transcript,
};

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
        let credential = self
            .mint(scope)
            .await
            .map_err(|error| VkError::AppAuth(Box::new(error)))?;
        Ok(AppGraphql {
            runtime: self,
            token: credential.token,
            transcript,
        })
    }
}

/// A GraphQL executor that authenticates as an App installation and meters
/// every request through the shared budget.
pub(crate) struct AppGraphql<'a, H, C> {
    /// Shared runtime that owns the transport, clock, and ledger.
    runtime: &'a AppRuntime<H, C>,
    /// Installation token for this repository and command.
    token: Secret,
    /// Optional transcript writer for request and response envelopes.
    transcript: Option<Transcript>,
}

impl<H: HttpPort, C: Clock> GraphqlExecutor for AppGraphql<'_, H, C> {
    async fn run_operation_as<Q, T>(&self, variables: Q::Variables) -> Result<T, VkError>
    where
        Q: GraphQLQuery,
        T: DeserializeOwned,
    {
        let body = Q::build_query(variables);
        let operation = body.operation_name.to_string();
        let payload = serde_json::to_value(&body).map_err(|error| {
            VkError::BadResponse(
                format!("serializing {operation} variables: {error}").into_boxed_str(),
            )
        })?;
        let budget = self.runtime.budget();
        let api = ApiClient::new(
            &self.runtime.http,
            &self.runtime.host.api_origin,
            &self.runtime.counts,
            &budget,
        );
        let response = api
            .graphql(&self.token, &payload)
            .await
            .map_err(|error| VkError::AppRequest(Box::new(error)))?;
        let status = response.status().as_u16();
        let body = String::from_utf8_lossy(response.body());
        write_transcript(
            self.transcript.as_ref(),
            TranscriptEntry {
                payload: &payload,
                operation: &operation,
                status,
                body: &body,
            },
        )
        .await;
        if !(200..300).contains(&status) {
            return Err(non_success_error(status, &body));
        }
        let decoded = decode_graphql_response(status, &body, &operation)?;
        Ok(decoded)
    }
}
