Feature: Decide on the checks a branch requires
  With --required a watch decides on the checks the base branch requires and
  on nothing else. A required check that has not reported is pending, and a
  policy that cannot be read whole gives no verdict.

  Scenario: A failing check that is not required does not fail the watch
    Given the base branch requires the check "build" by a ruleset
    And GitHub reports that "build" passed and "optional" failed
    When I run vk watch with "--required --json --timeout 10s"
    Then the exit code is 0
    And stdout is one result document with verdict "satisfied"
    And the result selects "required" checks

  Scenario: Without --required every observed check counts
    Given the base branch requires the check "build" by a ruleset
    And GitHub reports that "build" passed and "optional" failed
    When I run vk watch with "--json"
    Then the exit code is 1
    And the result selects "all_observed" checks

  Scenario: A required check that never reports is not success
    Given the base branch requires the check "build" by a ruleset
    And the base branch requires the check "deploy" by branch protection
    And GitHub reports a passing check at head "1111111111111111111111111111111111111111"
    When I run vk watch with "--required --json --timeout 3s"
    Then the exit code is 8
    And stdout is empty
    And the watch timed out blocked on "checks_pending"

  Scenario: A branch that requires nothing gives no verdict
    Given GitHub reports a passing check at head "1111111111111111111111111111111111111111"
    When I run vk watch with "--required --json --timeout 10s"
    Then the exit code is 5
    And stdout is empty
    And stderr is one diagnostic document with code "no_required_checks"

  Scenario: Branch protection that cannot be read gives no verdict
    Given the base branch requires the check "build" by a ruleset
    And the GitHub App may not read branch protection
    And GitHub reports a passing check at head "1111111111111111111111111111111111111111"
    When I run vk watch with "--required --json --timeout 10s"
    Then the exit code is 5
    And stdout is empty
    And stderr is one diagnostic document with code "requirements_unavailable"
    And no checks were read

  Scenario: A ruleset is not the whole policy
    Given the base branch requires the check "build" by a ruleset
    And GitHub refuses to show branch protection
    And GitHub reports a passing check at head "1111111111111111111111111111111111111111"
    When I run vk watch with "--required --json --timeout 10s"
    Then the exit code is 5
    And stdout is empty
    And stderr is one diagnostic document with code "requirements_unavailable"
