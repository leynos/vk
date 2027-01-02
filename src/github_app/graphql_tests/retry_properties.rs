//! Check retry and admission transitions through the App GraphQL adapter.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;

use http::{Request, Response};
use hyper::body::Bytes;
use ortho_config::MapEnv;
use proptest::prelude::*;
use serde_json::{Value, json};

use super::{MAX_READ_ATTEMPTS, client, ok_body, payload, runtime};
use crate::VkError;
use crate::github_app::budget::{LedgerStore, StoreError};
use crate::github_app::http::{HttpError, HttpPort, fake::FakeHttp};

/// A scripted HTTP port that observes the live budget lease before each send.
struct AdmittedHttp {
    script: FakeHttp,
    store: LedgerStore,
    admissions: RefCell<Vec<Result<Vec<String>, StoreError>>>,
}

impl AdmittedHttp {
    /// Observe the same ledger that the runtime uses for its request budget.
    fn new(state_dir: &Path) -> Self {
        let env = MapEnv::new().with_var("XDG_STATE_HOME", state_dir);
        Self {
            script: FakeHttp::default(),
            store: LedgerStore::locate(&env),
            admissions: RefCell::new(Vec::new()),
        }
    }
}

impl HttpPort for AdmittedHttp {
    async fn send(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        let current = self.store.peek(|ledger| {
            ledger
                .allowances
                .values()
                .flat_map(|allowance| allowance.leases.iter().map(|lease| lease.id.clone()))
                .collect()
        });
        self.admissions.borrow_mut().push(current);
        self.script.send(request).await
    }
}

/// Predict sends from the response sequence without using the adapter's loop.
fn expected_read(statuses: &[u16]) -> (usize, bool) {
    let mut attempts = 0;
    for status in statuses.iter().copied().chain(std::iter::once(200)) {
        attempts += 1;
        if status == 200 {
            return (attempts, true);
        }
        if status == 403 {
            return (attempts, false);
        }
        if attempts == MAX_READ_ATTEMPTS {
            return (attempts, false);
        }
    }
    (attempts, false)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn every_retry_has_a_new_admission(
        statuses in prop::collection::vec(
            prop_oneof![Just(200u16), Just(403u16), Just(502u16), Just(503u16)],
            0..7,
        )
    ) {
        let temp = tempfile::tempdir().expect("create state directory");
        let http = AdmittedHttp::new(temp.path());
        for status in statuses.iter().copied().chain(std::iter::once(200)) {
            let body = if status == 200 {
                ok_body(&json!({"viewer": {"login": "octo"}}))
            } else {
                json!({"message": "failure"})
            };
            http.script.reply(status, &body);
        }
        let runtime = runtime(http, temp.path());
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("create test runtime");
        let result = executor.block_on(client(&runtime, None).read::<Value>(&payload(), "TestOp"));
        let (expected_attempts, expected_success) = expected_read(&statuses);

        prop_assert_eq!(result.is_ok(), expected_success, "status sequence {:?}", statuses);
        prop_assert_eq!(runtime.http.script.sent().len(), expected_attempts, "status sequence {:?}", statuses);
        let admissions = runtime.http.admissions.borrow();
        prop_assert_eq!(admissions.len(), expected_attempts, "each send needs admission");
        let mut lease_ids = HashSet::new();
        for admission in admissions.iter() {
            let leases = admission.as_ref().expect("ledger observation succeeds");
            prop_assert_eq!(leases.len(), 1, "one lease must be live at each send");
            let lease = leases.first().expect("one live lease was asserted");
            prop_assert!(lease_ids.insert(lease), "each attempt must own a fresh lease");
        }
    }

    #[test]
    fn server_error_mutations_are_sent_once_and_uncertain(status in 500u16..=599) {
        let http = FakeHttp::default();
        http.reply(status, &json!({"message": "failure"}));
        let temp = tempfile::tempdir().expect("create state directory");
        let runtime = runtime(http, temp.path());
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("create test runtime");
        let result = executor.block_on(client(&runtime, None).mutate::<Value>(&payload(), "ResolveMutation"));

        prop_assert!(matches!(result, Err(VkError::AppMutationUncertain(_))), "status {} must be uncertain", status);
        prop_assert_eq!(runtime.http.sent().len(), 1, "mutation must be sent once for status {}", status);
    }
}
