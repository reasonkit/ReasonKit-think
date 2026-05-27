# Resource: reasoning://config/aliases

## Purpose

Expose currently active natural-language trigger aliases used by intent routing and autopilot.

## Payload

- `aliases`:
  - `auto`
  - `quick`
  - `explore`
  - `map`
  - `sketch`
  - `test`
  - `cot`
  - `tot`
  - `got`
  - `verification`
  - `governance`
  - `auditability`
  - `cleanup`

## Notes

- Update values via `set_reasoning_aliases`.
- Useful for team-level prompt conventions and onboarding.
- `cot`, `tot`, and `got` remain available as legacy/internal alias buckets.
- `reasoning://thinking-modes` uses these active aliases inside each mode
  contract.
