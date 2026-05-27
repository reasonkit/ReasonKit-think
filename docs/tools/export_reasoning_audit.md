# Tool: export_reasoning_audit

## Purpose

Export a complete machine-readable reasoning artifact for downstream agents and compliance review.

## Input

- `deliberation_id`
- `format`: `json`
- `include_raw_thoughts`: bool

## Output

- `audit_id`
- `export_path` or `payload`

## Includes

- session metadata
- graph snapshot
- verification matrix
- final route decision
- confidence and unresolved risks
