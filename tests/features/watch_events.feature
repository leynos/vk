Feature: Learn of changes from GitHub's event stream
  A watch of a pull request listens to GitHub's event stream when the account
  has one, and polls when it does not. Either way a verdict comes only from
  reading the pull request, never from what an event says.

  Scenario: An event ends the wait
    Given GitHub reports a check that is pending and then succeeds
    And GitHub streams an event after the first checks read
    When I run vk watch with "--json --timeout 20s"
    Then the exit code is 0
    And stdout is one result document with verdict "satisfied"
    And the result names the transport "sse"

  Scenario: A lost stream is reported and the watch goes on by polling
    Given GitHub reports a check that is pending twice and then succeeds
    And GitHub streams an event after the first checks read and hangs up after the second
    When I run vk watch with "--json --stream --timeout 20s"
    Then the exit code is 0
    And stdout is a stream of records ending with verdict "satisfied"
    And the stream reports the transport became "poll" because "event_stream_disconnected"

  Scenario: A reply that is not a stream is polled around
    Given GitHub reports a check that is pending and then succeeds
    And GitHub answers the event stream request with a JSON document
    When I run vk watch with "--json --timeout 20s"
    Then the exit code is 0
    And the result names the transport "poll"
    And GitHub received 1 event stream request

  Scenario: An account without event streams is polled
    Given GitHub reports a check that is pending and then succeeds
    When I run vk watch with "--json --timeout 20s"
    Then the exit code is 0
    And stdout is one result document with verdict "satisfied"
    And the result names the transport "poll"

  Scenario: The next watch does not ask again
    Given GitHub reports a check that is pending and then succeeds
    When I run vk watch with "--json --timeout 20s"
    And I run vk watch with "--json --timeout 20s"
    Then the exit code is 0
    And GitHub was asked for an event subscription 1 time

  Scenario: A required stream that is refused gives no verdict
    Given GitHub reports a check that is pending and then succeeds
    When I run vk watch with "--json --transport sse --timeout 20s"
    Then the exit code is 5
    And stdout is empty
    And stderr is one diagnostic document with code "transport_unavailable"
    And no checks were read

  Scenario: A workflow run is never watched over an event stream
    When I run vk with "watch https://github.com/leynos/example/actions/runs/42 --json --transport sse"
    Then the exit code is 5
    And stdout is empty
    And stderr is one diagnostic document with code "transport_unavailable"
    And the diagnostic accepts "poll"
