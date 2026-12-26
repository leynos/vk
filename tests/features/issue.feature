Feature: issue command boundary

  Scenario: issue records a successful operation
    Given the "issue" command with a "success" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

  Scenario: issue reports a GraphQL rejection
    Given the "issue" command with a "api" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

  Scenario: issue does not retry an HTTP rejection
    Given the "issue" command with a "http" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

  Scenario: issue rejects an invalid reference locally
    Given the "issue" command with a "invalid" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 0 operations

  Scenario: issue runs with an unwritable output stream
    Given the "issue" command with a "output" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

  Scenario: issue does not retry an HTTP 404
    Given the "issue" command with a "unknown" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

  Scenario: issue distinguishes a missing target from an HTTP failure
    Given the "issue" command with a "absent" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations
