Feature: Watch CI for a pull request revision
  Agents run vk watch to learn whether CI passed for one commit. Every
  outcome has a documented exit code, and with --json each stream carries at
  most one document.

  Scenario: Invalid options are reported in machine framing
    When I run vk watch with "--timeout 0s --json"
    Then the exit code is 2
    And stdout is empty
    And stderr is one diagnostic document with code "invalid_timeout"

  Scenario: An unsupported resource names the supported ones
    When I run vk with "watch https://github.com/leynos/example/issues/7 --json"
    Then the exit code is 2
    And stderr is one diagnostic document with code "unsupported_resource"
    And the diagnostic accepts "pull"
    And the diagnostic accepts "actions/runs"

  Scenario: A personal token on the command line is refused
    When I run vk with "--github-token example-token watch https://github.com/leynos/example/pull/7 --json"
    Then the exit code is 2
    And stderr is one diagnostic document with code "personal_token_conflict"
    And stderr does not contain "example-token"

  Scenario: Configuration cannot switch on machine framing
    Given the environment variable "VK_CMDS_WATCH_JSON" is "true"
    When I run vk watch with "--timeout 0s"
    Then the exit code is 2
    And stderr starts with "vk watch: "

  Scenario: Checks that pass are reported once, after verification
    Given GitHub reports a check that is pending and then succeeds
    When I run vk watch with "--json --timeout 30s"
    Then the exit code is 0
    And stdout is one result document with verdict "satisfied"
    And stderr is empty

  Scenario: A failed check on a later page fails the verdict
    Given GitHub reports a failed check on the second page
    When I run vk watch with "--json --timeout 30s"
    Then the exit code is 1
    And stdout is one result document with verdict "failed"

  Scenario: A passing check on another revision is not a pass
    Given GitHub reports a passing check at head "2222222222222222222222222222222222222222"
    When I run vk watch with "--json --timeout 30s --expect-head 1111111111111111111111111111111111111111"
    Then the exit code is 4
    And stdout is empty
    And stderr is one diagnostic document with code "head_superseded"

  Scenario: A push ends a watch unless it was asked to follow
    Given GitHub reports a pending check and then a passing check at head "2222222222222222222222222222222222222222"
    When I run vk watch with "--json --timeout 30s"
    Then the exit code is 4
    And stderr is one diagnostic document with code "head_superseded"

  Scenario: A followed push is reported for the new revision
    Given GitHub reports a pending check and then a passing check at head "2222222222222222222222222222222222222222"
    When I run vk watch with "--json --follow-head --timeout 30s"
    Then the exit code is 0
    And stdout is one result document with verdict "satisfied"
    And the result is for head "2222222222222222222222222222222222222222"

  Scenario: A progress stream ends with the result
    Given GitHub reports a check that is pending and then succeeds
    When I run vk watch with "--json --stream --timeout 30s"
    Then the exit code is 0
    And stderr is empty
    And stdout is a stream of records ending with verdict "satisfied"

  Scenario: A progress stream that cannot conclude carries no result
    Given GitHub reports a check that never finishes
    When I run vk watch with "--json --stream --timeout 3s"
    Then the exit code is 8
    And stdout is a stream of records with no result
    And stderr is one diagnostic document with code "timeout"

  Scenario: A personal token is never used
    Given the environment variable "GITHUB_TOKEN" is "ghp_personalTokenExample"
    And the GitHub App is not installed on the repository
    When I run vk watch with "--json --timeout 30s"
    Then the exit code is 3
    And stderr is one diagnostic document with code "app_not_installed"
    And no request to GitHub carries "ghp_personalTokenExample"
    And no checks were read

  Scenario: The deadline ends a watch that cannot conclude
    Given GitHub reports a check that never finishes
    When I run vk watch with "--json --timeout 3s"
    Then the exit code is 8
    And stdout is empty
    And stderr is one diagnostic document with code "timeout"

  Scenario: A malformed installation token is a local failure
    Given GitHub issues a token with an invalid header value
    When I run vk watch with "--json"
    Then the exit code is 5
    And stdout is empty
    And stderr is one diagnostic document with code "unexpected_response"
    And the local diagnostic describes request construction
    And no checks were read
