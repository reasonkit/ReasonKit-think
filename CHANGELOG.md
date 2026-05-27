# Changelog

All notable changes to ReasonKit Think are documented here.

## Unreleased

- Added `run_thinking_mode` as the recommended user-facing entry point for Auto,
  Quick, Explore, Map, Sketch, and Test workflows.
- Added native MCP resource discovery/read support for `reasoning://thinking-modes`
  and related reasoning resources.
- Hardened MCP input compatibility for JSON-stringified lists, bullet lists,
  numeric strings, boolean-like strings, and friendly graph node references.
- Added workflow JSON-RPC examples for Auto, Explore, Sketch, and Test.
- Expanded docs for Thinking Modes, provider boundaries, verification behavior,
  and practical adoption.
- Added feature-triage workflow guidance for agents evaluating TODO files with
  host filesystem reads followed by ReasonKit Auto and Map mode.
- Hardened compatibility for `reasoning_autopilot` mode hints,
  `get_thinking_history` with `deliberation_id`, and boolean-like audit flags.
- Removed default pseudo-evidence from Auto/autopilot verification; unsupported
  claims remain `DATA_DEFICIT` until caller evidence is supplied.
