//! Resolve a discussion only after lookup and any requested reply complete.

use crate::VkError;

/// Bind effects at the command boundary. Passing the reply as a future keeps
/// even its client construction behind a successful thread lookup.
pub(super) async fn execute(
    lookup: impl Future<Output = Result<String, VkError>>,
    reply: impl Future<Output = Result<bool, VkError>>,
    resolve: impl AsyncFnOnce(&str) -> Result<(), VkError>,
) -> Result<(), VkError> {
    let thread = lookup.await?;
    let posted = reply.await?;
    let result = resolve(&thread).await;
    if !posted {
        return result;
    }
    result.map_err(|error| VkError::RequestContext {
        context: concat!(
            "reply posted but resolution unconfirmed. ",
            "Check the thread before retrying without --message"
        )
        .into(),
        source: Box::new(error),
    })
}

#[cfg(test)]
mod tests {
    //! Check ordering, short-circuiting and partial-write reporting with no I/O.
    use super::*;
    use rstest::rstest;
    use std::cell::RefCell;

    #[rstest]
    #[case(false, false, &["lookup"])]
    #[case(true, false, &["lookup", "reply"])]
    #[case(true, true, &["lookup", "reply", "thread"])]
    #[tokio::test]
    async fn stops_after_a_failed_effect(
        #[case] found: bool,
        #[case] accepted: bool,
        #[case] expected: &[&str],
    ) {
        let calls = RefCell::new(Vec::new());
        let result = execute(
            async {
                calls.borrow_mut().push("lookup".to_owned());
                found
                    .then(|| "thread".to_owned())
                    .ok_or(VkError::MissingAuth)
            },
            async {
                calls.borrow_mut().push("reply".to_owned());
                accepted.then_some(true).ok_or(VkError::MissingAuth)
            },
            async |thread| {
                calls.borrow_mut().push(thread.to_owned());
                Ok(())
            },
        )
        .await;
        assert_eq!(
            calls.into_inner(),
            expected,
            "effects must stop at the first failure"
        );
        assert_eq!(
            result.is_ok(),
            found && accepted,
            "propagate the failed effect"
        );
    }

    #[rstest]
    #[case(false)]
    #[case(true)]
    #[tokio::test]
    async fn only_acknowledged_replies_need_recovery_guidance(#[case] posted: bool) {
        let result = execute(
            std::future::ready(Ok("thread".to_owned())),
            std::future::ready(Ok(posted)),
            async |_| Err(VkError::MissingAuth),
        )
        .await;
        let error = result.expect_err("resolution failed");
        assert_eq!(
            matches!(error, VkError::RequestContext { .. }),
            posted,
            "only acknowledged replies need recovery guidance"
        );
    }
}
