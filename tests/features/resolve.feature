Feature: resolve command boundary

  Scenario: resolve records a successful operation
    Given the "resolve" command with a "success" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 2 operations

  Scenario: resolve reports a GraphQL rejection
    Given the "resolve" command with a "api" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

  Scenario: resolve does not retry an HTTP rejection
    Given the "resolve" command with a "http" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

  Scenario: resolve rejects an invalid reference locally
    Given the "resolve" command with a "invalid" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 0 operations

  Scenario: resolve runs with an unwritable output stream
    Given the "resolve" command with a "output" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 2 operations

  Scenario: resolve does not replay a failed mutation
    Given the "resolve" command with a "mutation" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 2 operations

  Scenario: resolve does not mutate an absent discussion
    Given the "resolve" command with a "missing" case
    When the client runs against the scripted endpoint
    Then the command result matches the case
    And the endpoint received 1 operations

  Scenario Outline: resolve does not mutate after an incomplete search
    Given the "resolve" command with a "<case>" case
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
      | null_comment_id      |
