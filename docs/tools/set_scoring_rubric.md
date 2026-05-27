# Tool: set_scoring_rubric

## Purpose

Configure the scoring rubric for a deliberation session. This sets the dimension weights used by `score_thoughts` to prioritize what matters for the current problem type. Weights are normalized automatically by the server.

## Input

- `deliberation_id`: string (required)
- `preset`: string (optional) - Applies predefined weight distributions. Valid presets:
  - `balanced` (default)
  - `creative` (novelty-heavy)
  - `analytical` (coherence and evidence)
  - `decision` (evidence and certainty)
  - `research` (evidence-heavy)
- `correctness_proxy_weight`: number (optional) - Weight for lexical coherence with parent/goal.
- `evidence_quality_weight`: number (optional) - Weight for evidence signal density.
- `risk_weight`: number (optional) - Weight for risk assessment.
- `cost_weight`: number (optional) - Weight for conciseness (inverted internally).
- `novelty_weight`: number (optional) - Weight for semantic novelty vs. peers.
- `certainty_weight`: number (optional) - Weight for certainty/confidence (inverted internally).
- `conciseness_weight`: number (optional) - Alias for cost.
- `reset`: boolean (optional) - If `true`, clears the custom session rubric and reverts to global defaults.

## Output

- `deliberation_id`: string
- `effective_weights`: object - Shows exactly what normalized weights are active for the session.

## Behavior

- Manual weights override preset values if both are supplied.
- All weights are normalized to sum to `1.0`.
- The configured weights apply to all subsequent `score_thoughts` calls unless explicitly overridden per-call.

## Errors

- Unknown deliberation ID.
