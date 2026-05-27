# Tool: evaluate_reasoning_quality

## Purpose

Evaluate the metacognitive quality of a deliberation session. This tool acts as an advanced audit mechanism prior to consensus. It detects cognitive biases, identifies blind spots in reasoning coverage, computes an overall quality score (0–1), assigns a qualitative tier, and returns prioritized recommendations for next steps.

## Input

- `deliberation_id`: string (required)
- `bias_detection_level`: string (`basic` | `full`) - Determines the depth of cognitive bias checks. Defaults to `full` (detects anchoring, confirmation, availability heuristic, bandwagon, premature closure, false dichotomy, and overconfidence). `basic` limits detection to anchoring and confirmation.
- `include_recommendations`: boolean - Whether to generate actionable next steps. Defaults to `true`.

## Output

- `deliberation_id`: string
- `quality_score`: number (0.0 to 1.0)
- `quality_tier`: string (`Excellent` | `Good` | `Adequate` | `Poor` | `Inadequate`)
- `biases_detected`: array of detected bias objects (type, severity, description).
- `blind_spots`: array of identified gaps in reasoning (e.g., missing counterfactuals, untested critical assumptions).
- `recommendations`: array of prioritized tool calls or analytical adjustments.
- `analysis`: provenance and limitation metadata.

## Behavior

- Analyzes the DAG's structural health, branching diversity, verification matrix completeness, and assumption ledger.
- A low `quality_score` (e.g., `< 0.6`) indicates that the reasoning graph is fragile and may fail strict `consensus_answer` policy gates.
- Emits `analysis.mode = heuristic`; callers should not treat the meta-cognitive output as model-backed semantic assessment.

## Errors

- Unknown deliberation ID.
