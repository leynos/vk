//! Check the order of a resolution and its partial success without HTTP.
//!
//! A fake port records every call and fails the one a case names.

use super::*;
use crate::ref_parser::RepoInfo;
use rstest::rstest;
use std::sync::Mutex;
#[cfg(feature = "unstable-rest-resolve")]
use std::time::Duration;

/// One call made through the port.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Call {
    Lookup,
    #[cfg(feature = "unstable-rest-resolve")]
    Reply(String),
    Resolve(String),
}

/// A port that records its calls.
#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<Call>>,
    lookup_fails: bool,
    resolve_fails: bool,
    /// What a reply returns; `None` makes it fail.
    #[cfg(feature = "unstable-rest-resolve")]
    reply: Option<ReplyOutcome>,
}

impl Fake {
    fn record(&self, call: Call) {
        self.calls.lock().expect("lock calls").push(call);
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().expect("lock calls").clone()
    }
}

/// The failure a fake operation returns.
fn failure(operation: &str) -> VkError {
    VkError::BadResponse(operation.into())
}

#[expect(clippy::unused_async_trait_impl, reason = "the fake answers at once")]
impl ResolutionApi for Fake {
    async fn thread_id(&self, _reference: CommentRef<'_>) -> Result<String, VkError> {
        self.record(Call::Lookup);
        if self.lookup_fails {
            return Err(failure("lookup"));
        }
        Ok("thread".into())
    }

    #[cfg(feature = "unstable-rest-resolve")]
    async fn reply(&self, _reference: CommentRef<'_>, body: &str) -> Result<ReplyOutcome, VkError> {
        self.record(Call::Reply(body.into()));
        self.reply.ok_or_else(|| failure("reply"))
    }

    async fn resolve(&self, thread_id: &str) -> Result<(), VkError> {
        self.record(Call::Resolve(thread_id.into()));
        if self.resolve_fails {
            return Err(failure("resolve"));
        }
        Ok(())
    }
}

/// Run one resolution of a fixed comment against `api`.
async fn run(api: &Fake, message: Option<&str>) -> Result<(), ResolveError> {
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };
    let reference = CommentRef {
        repo: &repo,
        pull_number: 1,
        comment_id: 2,
    };
    resolve_comment(api, reference, &options(message)).await
}

/// Options carrying `message`, which only a feature build can hold.
fn options(message: Option<&str>) -> ResolveOptions<'static> {
    #[cfg(not(feature = "unstable-rest-resolve"))]
    assert!(message.is_none(), "this build cannot send a message");
    ResolveOptions {
        transcript: None,
        #[cfg(feature = "unstable-rest-resolve")]
        message: message.map(str::to_owned),
        #[cfg(feature = "unstable-rest-resolve")]
        timeout: Duration::from_secs(1),
        #[cfg(feature = "unstable-rest-resolve")]
        connect_timeout: Duration::from_secs(1),
    }
}

/// The lookup comes before the resolution. The call is written out in full and is
/// the same in both builds, so a feature-gated parameter on `resolve_comment`
/// fails to compile in one of them.
#[tokio::test]
async fn looks_the_thread_up_before_resolving_in_every_build() {
    let api = Fake::default();
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };
    let reference = CommentRef {
        repo: &repo,
        pull_number: 1,
        comment_id: 2,
    };
    let options = options(None);
    resolve_comment(&api, reference, &options)
        .await
        .expect("resolution succeeds");
    assert_eq!(
        api.calls(),
        [Call::Lookup, Call::Resolve("thread".into())],
        "expected the lookup, then the resolution"
    );
}

#[tokio::test]
async fn a_failed_lookup_writes_nothing() {
    let api = Fake {
        lookup_fails: true,
        ..Fake::default()
    };
    let message = cfg!(feature = "unstable-rest-resolve").then_some("thanks");
    let error = run(&api, message).await.expect_err("lookup fails");
    assert!(
        matches!(error, ResolveError::Api(_)),
        "expected ResolveError::Api for a failed lookup, got {error:?}"
    );
    assert_eq!(
        api.calls(),
        [Call::Lookup],
        "expected no call after a failed lookup"
    );
}

#[cfg(feature = "unstable-rest-resolve")]
#[rstest]
#[case::posted(ReplyOutcome::Posted)]
#[case::target_gone(ReplyOutcome::NotPosted)]
#[tokio::test]
async fn replies_between_lookup_and_resolution(#[case] outcome: ReplyOutcome) {
    let api = Fake {
        reply: Some(outcome),
        ..Fake::default()
    };
    run(&api, Some("thanks"))
        .await
        .expect("resolution succeeds");
    assert_eq!(
        api.calls(),
        [
            Call::Lookup,
            Call::Reply("thanks".into()),
            Call::Resolve("thread".into())
        ],
        "expected lookup, reply, then resolution for a {outcome:?} reply"
    );
}

#[cfg(feature = "unstable-rest-resolve")]
#[rstest]
#[case::empty("")]
#[case::whitespace(" \t\n")]
#[tokio::test]
async fn a_blank_body_is_not_sent(#[case] body: &str) {
    let api = Fake::default();
    run(&api, Some(body)).await.expect("resolution succeeds");
    assert_eq!(
        api.calls(),
        [Call::Lookup, Call::Resolve("thread".into())],
        "expected no reply call for the blank body {body:?}"
    );
}

#[cfg(feature = "unstable-rest-resolve")]
#[tokio::test]
async fn a_failed_reply_leaves_the_thread_unresolved() {
    let api = Fake::default();
    let error = run(&api, Some("thanks")).await.expect_err("reply fails");
    assert!(
        matches!(error, ResolveError::Api(_)),
        "expected ResolveError::Api for a failed reply, got {error:?}"
    );
    assert_eq!(
        api.calls(),
        [Call::Lookup, Call::Reply("thanks".into())],
        "expected no resolution after a failed reply"
    );
}

/// Only an acknowledged reply turns a failed resolution into a partial one.
#[cfg(feature = "unstable-rest-resolve")]
#[rstest]
#[case::posted(ReplyOutcome::Posted, true)]
#[case::target_gone(ReplyOutcome::NotPosted, false)]
#[tokio::test]
async fn reports_a_partial_success_only_after_a_posted_reply(
    #[case] outcome: ReplyOutcome,
    #[case] partial: bool,
) {
    let api = Fake {
        reply: Some(outcome),
        resolve_fails: true,
        ..Fake::default()
    };
    let error = run(&api, Some("thanks"))
        .await
        .expect_err("resolution fails");
    assert_eq!(
        matches!(error, ResolveError::ReplyPostedResolutionUnconfirmed(_)),
        partial,
        "expected ReplyPostedResolutionUnconfirmed to be {partial} for a {outcome:?} reply, \
         got {error:?}"
    );
}

#[rstest]
#[tokio::test]
async fn a_failed_resolution_without_a_reply_is_a_plain_failure() {
    let api = Fake {
        resolve_fails: true,
        ..Fake::default()
    };
    let error = run(&api, None).await.expect_err("resolution fails");
    assert!(
        matches!(error, ResolveError::Api(_)),
        "expected ResolveError::Api without a reply, got {error:?}"
    );
}
