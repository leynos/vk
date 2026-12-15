Feature: Watch one attempt of an Actions workflow run
  Agents run vk watch on a workflow run URL to learn whether that execution
  passed. The watch is bound to the attempt it first sees and never follows a
  re-run.

  Scenario: A workflow run that passes is reported with its attempt
    Given GitHub reports a workflow run on attempt 2 that is running and then passes
    When I run vk with "watch https://github.com/leynos/example/actions/runs/42 --json --timeout 30s"
    Then the exit code is 0
    And stdout is one result document with verdict "satisfied"
    And the result is for attempt 2 of workflow run "42"
    And no checks were read

  Scenario: A workflow run that fails exits with one
    Given GitHub reports a workflow run on attempt 1 that fails
    When I run vk with "watch https://github.com/leynos/example/actions/runs/42 --json --timeout 30s"
    Then the exit code is 1
    And stdout is one result document with verdict "failed"

  Scenario: A re-run ends the watch instead of being followed
    Given GitHub reports a workflow run that is re-run while it is watched
    When I run vk with "watch https://github.com/leynos/example/actions/runs/42 --json --timeout 30s"
    Then the exit code is 4
    And stdout is empty
    And stderr is one diagnostic document with code "attempt_superseded"

  Scenario: An attempt that is no longer current is not answered by a later one
    Given GitHub reports a workflow run on attempt 2 that is running and then passes
    When I run vk with "watch https://github.com/leynos/example/actions/runs/42/attempts/1 --json --timeout 30s"
    Then the exit code is 4
    And stdout is empty
    And stderr is one diagnostic document with code "attempt_superseded"

  Scenario: Pull request options are refused for a workflow run
    When I run vk with "watch https://github.com/leynos/example/actions/runs/42 --json --follow-head"
    Then the exit code is 2
    And stdout is empty
    And stderr is one diagnostic document with code "pull_request_only_option"
