Feature: Share one GitHub request allowance between watches
  Every vk watch on a host draws on the same GitHub App allowance. Watches
  keep a shared ledger so that together they leave a reserve unspent, honour
  a pause GitHub asks for, and never poll without knowing what is left.

  Scenario: Reads stop when the allowance is down to its reserve
    Given GitHub reports a check that never finishes
    And GitHub has 1501 points of its GraphQL allowance left
    When I run vk watch with "--json --timeout 1s"
    Then the exit code is 8
    And the watch timed out blocked on "quota_reserve"
    And GitHub received 1 checks read

  Scenario: A second watch does not spend what the first found exhausted
    Given GitHub reports a check that never finishes
    And GitHub has 1501 points of its GraphQL allowance left
    When I run vk watch with "--json --timeout 1s"
    And I run vk watch with "--json --timeout 1s"
    Then the exit code is 8
    And the watch timed out blocked on "quota_reserve"
    And GitHub received 1 checks read

  Scenario: A second watch honours a pause the first was told about
    Given GitHub reports a check that never finishes
    And GitHub refuses the next checks read for 60 seconds
    When I run vk watch with "--json --timeout 1s"
    And I run vk watch with "--json --timeout 1s"
    Then the exit code is 8
    And the watch timed out blocked on "rate_limit_cooldown"
    And GitHub received 1 checks read

  Scenario: A damaged ledger stops every request
    Given GitHub reports a check that never finishes
    And the quota ledger is damaged
    When I run vk watch with "--json --timeout 1s"
    Then the exit code is 8
    And the watch timed out blocked on "quota_ledger_unavailable"
    And GitHub received no requests
