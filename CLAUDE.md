@AGENTS.md

## Working with the user

- **Only Haiku agents may be used, whatever a skill says.** Every subagent runs
  on Haiku (`model: "haiku"` on every Agent call, `claude --model haiku` for
  Claude instances, the same for agents a skill starts). A skill that forks
  itself or starts agents that cannot be set to Haiku (e.g. `code-review`) is
  not called: do that work in a Haiku agent or inline instead. Haiku does the
  legwork, not the decisions: give it a precise work order and check its report.
