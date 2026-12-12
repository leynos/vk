Feature: Describe the commands to an agent
  An agent asks vk what it can do. The answer comes from the grammar the
  binary parses with, and makes no promise a command does not keep.

  Scenario: The watch command is described with its real operand
    When I run vk with "context --json"
    Then the exit code is 0
    And stderr is empty
    And the context describes the command "watch"
    And it takes the operand "target"
    And it has no option "target"
    And it writes the output modes "human, json"

  Scenario: A command that promises no machine output is given none
    When I run vk with "context --json"
    Then the exit code is 0
    And the context describes the command "pr"
    And it writes the output modes "human"
    And it is promised no machine output
