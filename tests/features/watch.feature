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
