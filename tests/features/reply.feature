Feature: Reply as one verified dedicated account

  Scenario: Answer a top-level bot comment
    Given a conversation with "a bot"
    When I reply to "issuecomment-4001"
    Then the command exits 0 after 1 write
    And the reply asks the bot to quote its tracking ID

  Scenario: Answer a person without asking for a response
    Given a conversation with "a person"
    When I reply to "issuecomment-4002"
    Then the command exits 0 after 1 write
    And the person receives a mention and a hidden marker

  Scenario: Reply to a later review comment
    Given a conversation with "a nested comment"
    When I reply to "discussion_r5002"
    Then the command exits 0 after 1 write
    And the reply is attached to root 5001

  Scenario: Protect the lifecycle identity
    Given a conversation with "the lifecycle account"
    When I reply to "issuecomment-4002"
    Then the command exits 3 after 0 writes
    And the diagnostic reports "unexpected_owner_identity" and "not_posted"

  Scenario: Respect a rate limit
    Given a conversation with "a rate limit"
    When I reply to "issuecomment-4002"
    Then the command exits 6 after 1 write
    And the diagnostic reports "rate_limited" and "not_posted"
    And the retry delay is 60 seconds

  Scenario: Recover a stored write after a disconnect
    Given a conversation with "a stored write and a disconnect"
    When I reply to "issuecomment-4002"
    Then the command exits 0 after 1 write
    And the discussion was checked for the uncertain write

  Scenario: Remain uncertain after an empty reconciliation
    Given a conversation with "a disconnect without storage"
    When I reply to "issuecomment-4002"
    Then the command exits 5 after 1 write
    And the discussion was checked for the uncertain write
    And the diagnostic reports "write_outcome_unknown" and "unknown"

  Scenario: Prefer the original over an echo
    Given a conversation with "a tracking ID echo and the original"
    When I repeat the reply to "discussion_r5002"
    Then the command exits 0 after 0 writes
    And the earlier reply was identified

  Scenario: Reject a match in the wrong thread
    Given a conversation with "an identical reply under another root"
    When I repeat the reply to "discussion_r5002"
    Then the command exits 2 after 0 writes
    And the diagnostic reports "tracking_id_conflict" and "not_posted"

  Scenario: Fail verification when the stored body differs
    Given a conversation with "an altered read-back"
    When I reply to "issuecomment-4002"
    Then the command exits 5 after 1 write
    And the diagnostic reports "read_back_mismatch" and "posted"

  Scenario: Never follow a redirect to another origin
    Given a conversation with "a redirect"
    When I reply to "issuecomment-4002"
    Then the redirected origin was never contacted

  Scenario: Look up the trusted account in an isolated child
    Given a conversation with "a trusted gh lookup"
    When I reply to "issuecomment-4002"
    Then the command exits 0 after 1 write
    And the person receives a mention and a hidden marker

  Scenario: Refuse a failed trusted account lookup
    Given a conversation with "a failed gh lookup"
    When I reply to "issuecomment-4002"
    Then the command exits 3 after 0 writes
    And the diagnostic reports "lifecycle_identity_unavailable" and "not_posted"

  Scenario: Preview with a caller-supplied tracking ID
    Given a conversation with "a preview"
    When I repeat the reply to "issuecomment-4002"
    Then the preview contains the requested marker and no write

  Scenario: Merge selected preferences without trusting selected credentials
    Given a conversation with "a hostile selected configuration"
    When I reply to "discussion_r5002"
    Then the command exits 0 after 1 write
    And only the selected preferences affected the reply

  Scenario: Refuse a different comment returned by GitHub
    Given a conversation with "a different comment"
    When I reply to "issuecomment-4002"
    Then the command exits 4 after 0 writes
    And the diagnostic reports "target_mismatch" and "not_posted"
    And the last request fetched the referenced comment

  Scenario: Reject the wrong pull request number
    Given a conversation with "the wrong reference number"
    When I reply to "issuecomment-4002"
    Then the command exits 4 after 0 writes
    And the diagnostic reports "target_mismatch" and "not_posted"
    And the last request fetched the referenced comment

  Scenario: Report a vanished target even after a successful read
    Given a conversation with "a target deleted just before posting"
    When I reply to "issuecomment-4002"
    Then the command exits 4 after 1 write
    And the diagnostic reports "target_gone" and "not_posted"
    And the missing target stopped the write without verification

  Scenario: Read preferences and trusted settings from the default file
    Given a conversation with "default command preferences"
    When I reply to "discussion_r5002"
    Then the command exits 0 after 1 write
    And the default file enabled JSON and an inline mention

  Scenario: Stop before posting when the discussion cannot be listed
    Given a conversation with "an incomplete listing"
    When I repeat the reply to "discussion_r5002"
    Then the command exits 5 after 0 writes
    And the diagnostic reports "duplicate_check_incomplete" and "not_posted"

  Scenario: Reject a verified body returned under another root
    Given a conversation with "a misplaced read-back"
    When I reply to "discussion_r5002"
    Then the command exits 5 after 1 write
    And the diagnostic reports "read_back_mismatch" and "posted"

  Scenario: Preserve uncertainty at the deadline after dispatch
    Given a conversation with "a stalled POST"
    When I reply to "issuecomment-4002"
    Then the command exits 5 after 1 write
    And the diagnostic reports "write_outcome_unknown" and "unknown"

  Scenario: Require a timestamp on the verified reply
    Given a conversation with "a missing server timestamp"
    When I reply to "issuecomment-4002"
    Then the command exits 5 after 1 write
    And the diagnostic reports "read_back_failed" and "posted"

  Scenario: Preview a pool account without writing
    Given a two-account token pool with "a valid conversation"
    When I preview as "reply-reviewer-b" to "discussion_r5002"
    Then the preview names "writer-b" without writing
    And only credential "b" was used
    And the requests were "GET /user, GET /repos/acme/widgets/pulls/comments/5002"

  Scenario: Preview the first pool account without writing
    Given a two-account token pool with "a valid conversation"
    When I preview as "reply-reviewer-a" to "discussion_r5002"
    Then the preview names "writer" without writing
    And only credential "a" was used
    And the requests were "GET /user, GET /repos/acme/widgets/pulls/comments/5002"

  Scenario: Post as the first pool account
    Given a two-account token pool with "a valid conversation"
    When I reply as "reply-reviewer-a" to "issuecomment-4002"
    Then the command exits 0 after 1 write
    And the reply author is "writer"
    And only credential "a" was used
    And the requests were "GET /user, GET /repos/acme/widgets/issues/comments/4002, POST /repos/acme/widgets/issues/123/comments, GET /repos/acme/widgets/issues/comments/6001"

  Scenario: Post as the second pool account
    Given a two-account token pool with "a valid conversation"
    When I reply as "reply-reviewer-b" to "issuecomment-4002"
    Then the command exits 0 after 1 write
    And the reply author is "writer-b"
    And only credential "b" was used
    And the requests were "GET /user, GET /repos/acme/widgets/issues/comments/4002, POST /repos/acme/widgets/issues/123/comments, GET /repos/acme/widgets/issues/comments/6001"

  Scenario: Select the sole entry in a single-entry token pool
    Given a single-entry token pool with "a valid conversation"
    When I reply to "issuecomment-4002"
    Then the command exits 0 after 1 write
    And the reply author is "writer"
    And only credential "a" was used
    And the requests were "GET /user, GET /repos/acme/widgets/issues/comments/4002, POST /repos/acme/widgets/issues/123/comments, GET /repos/acme/widgets/issues/comments/6001"

  Scenario: Require explicit selection for a multi-entry pool
    Given a two-account token pool with "a valid conversation"
    When I reply to "issuecomment-4002"
    Then the command exits 2 after 0 writes
    And the diagnostic reports "credential_selection_required" and "not_posted"
    And no request was sent

  Scenario: Ignore a project-selected pool credential
    Given a two-account token pool with "a hostile selected configuration"
    When I reply to "discussion_r5002"
    Then the command exits 2 after 0 writes
    And the diagnostic reports "credential_selection_required" and "not_posted"
    And no request was sent

  Scenario: Ignore an environment-selected project file for pool selection
    Given a two-account token pool with "a hostile environment-selected configuration"
    When I reply to "discussion_r5002"
    Then the command exits 2 after 0 writes
    And the diagnostic reports "credential_selection_required" and "not_posted"
    And no request was sent

  Scenario: Host pool selection ignores project configuration
    Given a two-account token pool with "a hostile selected configuration"
    When I reply as "reply-reviewer-a" to "discussion_r5002"
    Then the command exits 0 after 1 write
    And only the selected preferences affected the reply
    And the reply author is "writer"
    And only credential "a" was used
    And the requests were "GET /user, GET /repos/acme/widgets/pulls/comments/5002, POST /repos/acme/widgets/pulls/123/comments/5001/replies, GET /repos/acme/widgets/pulls/comments/6001"

  Scenario: Host pool selection ignores an environment-selected project file
    Given a two-account token pool with "a hostile environment-selected configuration"
    When I reply as "reply-reviewer-a" to "discussion_r5002"
    Then the command exits 0 after 1 write
    And only the selected preferences affected the reply
    And the reply author is "writer"
    And only credential "a" was used
    And the requests were "GET /user, GET /repos/acme/widgets/pulls/comments/5002, POST /repos/acme/widgets/pulls/123/comments/5001/replies, GET /repos/acme/widgets/pulls/comments/6001"

  Scenario: Refuse the lifecycle account without trying another pool entry
    Given a two-account token pool with "the lifecycle account"
    When I reply as "reply-reviewer-a" to "issuecomment-4002"
    Then the command exits 3 after 0 writes
    And the diagnostic reports "unexpected_owner_identity" and "not_posted"
    And only credential "a" was used
    And the requests were "GET /user"

  Scenario: Never switch credential after a refused preflight
    Given a two-account token pool with "a selected preflight refusal"
    When I reply as "reply-reviewer-a" to "issuecomment-4002"
    Then the command exits 3 after 0 writes
    And the diagnostic reports "permission_denied" and "not_posted"
    And only credential "a" was used
    And the requests were "GET /user"

  Scenario: Never retry a rate-limited write with another pool entry
    Given a two-account token pool with "a rate limit"
    When I reply as "reply-reviewer-a" to "issuecomment-4002"
    Then the command exits 6 after 1 write
    And the diagnostic reports "rate_limited" and "not_posted"
    And the retry delay is 60 seconds
    And only credential "a" was used
    And the requests were "GET /user, GET /repos/acme/widgets/issues/comments/4002, POST /repos/acme/widgets/issues/123/comments"

  Scenario: Never retry a refused write with another pool entry
    Given a two-account token pool with "post status 422"
    When I reply as "reply-reviewer-b" to "issuecomment-4002"
    Then the command exits 1 after 1 write
    And the diagnostic reports "rejected" and "not_posted"
    And only credential "b" was used
    And the requests were "GET /user, GET /repos/acme/widgets/issues/comments/4002, POST /repos/acme/widgets/issues/123/comments"

  Scenario: Recover a pool write after a disconnect
    Given a two-account token pool with "a stored write and a disconnect"
    When I reply as "reply-reviewer-b" to "issuecomment-4002"
    Then the command exits 0 after 1 write
    And the discussion was checked for the uncertain write
    And the reply author is "writer-b"
    And only credential "b" was used
    And the requests were "GET /user, GET /repos/acme/widgets/issues/comments/4002, POST /repos/acme/widgets/issues/123/comments, GET /repos/acme/widgets/issues/123/comments, GET /repos/acme/widgets/issues/comments/6001"

  Scenario: Reject a copied body from another account during reconciliation
    Given a two-account token pool with "a copied write and a disconnect"
    When I reply as "reply-reviewer-b" to "issuecomment-4002"
    Then the command exits 5 after 1 write
    And the discussion was checked for the uncertain write
    And the diagnostic reports "write_outcome_unknown" and "unknown"
    And only credential "b" was used
    And the requests were "GET /user, GET /repos/acme/widgets/issues/comments/4002, POST /repos/acme/widgets/issues/123/comments, GET /repos/acme/widgets/issues/123/comments"

  Scenario: Keep an ambiguous pool write unknown without switching
    Given a two-account token pool with "a disconnect without storage"
    When I reply as "reply-reviewer-a" to "issuecomment-4002"
    Then the command exits 5 after 1 write
    And the discussion was checked for the uncertain write
    And the diagnostic reports "write_outcome_unknown" and "unknown"
    And only credential "a" was used
    And the requests were "GET /user, GET /repos/acme/widgets/issues/comments/4002, POST /repos/acme/widgets/issues/123/comments, GET /repos/acme/widgets/issues/123/comments"

  Scenario: Reuse an earlier reply from another identity in a pool
    Given a two-account token pool with "a tracking ID echo and the original"
    When I repeat the reply as "reply-reviewer-b" to "discussion_r5002"
    Then the command exits 0 after 0 writes
    And the earlier reply was identified
    And only credential "b" was used
    And the requests were "GET /user, GET /repos/acme/widgets/pulls/comments/5002, GET /repos/acme/widgets/pulls/123/comments"
