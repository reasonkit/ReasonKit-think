# Resource: reasoning://thinking-modes

## Purpose

Expose the first-class Thinking Mode catalog used by `run_thinking_mode`,
`reasoning_intent_router`, and `reasoning_autopilot`.

This is the machine-readable contract for the user-facing vocabulary:

- `Auto`
- `Quick`
- `Explore`
- `Map`
- `Sketch`
- `Test`

## Payload

- `uri`: `reasoning://thinking-modes`
- `version`: catalog schema version
- `default_mode`: `auto`
- `default_tool`: `run_thinking_mode`
- `compatibility_default_tool`: `reasoning_autopilot`
- `mode_order`: stable display/order list
- `modes`: one contract per Thinking Mode
- `compatibility`: mapping from public mode names to older internal values/tools
- `resource_contract`: how clients should load/use the resource

Each mode contract includes:

- `mode`
- `display_name`
- `internal_method`
- `compatible_internal_values`
- `purpose`
- `user_promise`
- `aliases`
- `estimated_cost`
- `default_profile`
- `primary_tools`
- `prompt_packs`
- `resources`
- `required_behavior`
- `safety_rules`
- `output_expectations`

## Behavior

- Reflects active aliases from `reasoning://config/aliases`.
- Keeps legacy compatibility visible without making users learn CoT/ToT/GoT first.
- Defines safety rules as part of the mode contract, not as prose-only docs.
- Available through native MCP `resources/read` as well as the
  `read_reasoning_resource` compatibility tool.

## Notes

- `Auto` is the default user-facing mode.
- `Test` means claim verification and governance. It does not run unit tests,
  integration tests, shell commands, or application test suites.
- Heuristic provider limitations still apply; mode metadata does not imply
  model-backed semantic confidence.
