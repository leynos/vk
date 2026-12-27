Feature: pr command boundary

  Scenario: pr records a successful operation
    Given the "pr" command with a "success" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 2 operations

  Scenario: pr reports no unresolved threads
    Given the "pr" command with a "empty" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

  Scenario: pr reports a GraphQL rejection
    Given the "pr" command with a "api" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

  Scenario: pr does not retry an HTTP rejection
    Given the "pr" command with a "http" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

  Scenario: pr rejects an invalid reference locally
    Given the "pr" command with a "invalid" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 0 operations

  Scenario: pr runs with an unwritable output stream
    Given the "pr" command with a "output" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

  Scenario: pr does not retry forbidden reads
    Given the "pr" command with a "forbidden" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

  Scenario: pr distinguishes an absent discussion
    Given the "pr" command with a "missing" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

  Scenario Outline: pr does not report an incomplete discussion as missing
    Given the "pr" command with a "<case>" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

    Examples:
      | case          |
      | null_nodes    |
      | null_entry    |
      | omitted_nodes |
      | null_comment_list    |
      | omitted_comment_list |
      | null_comment_entry   |

  Scenario: pr rejects an incomplete later comment page
    Given the "pr" command with a "paged_null_comment_list" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 2 operations
