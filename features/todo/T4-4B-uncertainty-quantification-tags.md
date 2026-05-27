# T4-4B: Uncertainty Quantification Tags

**Tier:** 4 — Probabilistic Reasoning Layer  
**Priority:** P3  
**Status:** TODO  
**Effort:** Low (1 day)  
**Depends on:** T4-4A (BayesianBelief for confidence values)

---

## Problem Statement

The current system treats all uncertainty the same: a confidence score is a single number. But there are fundamentally **different types** of uncertainty, and they have different remedies:

- **Aleatory uncertainty** (irreducible randomness): "The coin flip outcome is uncertain." More data won't help.
- **Epistemic uncertainty** (knowledge gaps): "I don't know what the server load will be." More data CAN help.
- **Model bias** (systematic error): "My framework may not apply to this domain." Requires a different model.
- **Ambiguity** (multiple valid interpretations): "This requirement could mean two things." Requires clarification.

Conflating these four types leads to wrong remediation strategies. Tagging nodes with their uncertainty type makes explicit what kind of work is needed to reduce it.

---

## Academic Research

### Aleatory vs. Epistemic Uncertainty (Hora, 1996)
- "Aleatory and Epistemic Uncertainty in Probability Elicitation" — Reliability Engineering & System Safety
- Aleatory = uncertainty due to inherent randomness (weather, quantum phenomena)
- Epistemic = uncertainty due to lack of knowledge (can be reduced by information gathering)
- This distinction is critical in risk analysis and AI/ML (model uncertainty vs. data uncertainty)

### Deep Uncertainty (Walker et al., 2003)
- "Defining Uncertainty: A Conceptual Basis for Uncertainty Management in Model-Based Decision Support"
- Level 1: "Known knowns" (no uncertainty)
- Level 2: Deterministic knowns (ranges)
- Level 3: Stochastic knowns (probability distributions)
- Level 4: Deep uncertainty (scenarios, no probability)
- Level 5: Genuine ignorance (don't know what we don't know)

### Conformal Prediction / Prediction Intervals (Venn & Shafer)
- Quantifying "I know this prediction could be wrong, here's how wrong"
- **Application:** Nodes with `ModelBias` tag should include bias direction estimate

### Calibration vs. Resolution (Murphy, 1973)
- A confidence score can be well-calibrated (right on average) but have low resolution (same value for everything)
- Uncertainty tags improve resolution by forcing specificity about the type of uncertainty

---

## Core Architecture

### `UncertaintyType` Enum

```rust
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum UncertaintyType {
    /// Inherent randomness — cannot be reduced by more information
    /// Example: "Deployment timing depends on network conditions (unpredictable)"
    Aleatory {
        /// Estimated variance/spread [0, 1] — how wide is the uncertainty?
        variance: f64,
    },

    /// Knowledge gap — CAN be reduced by gathering information
    /// Example: "Don't know actual user retention rate — need analytics data"
    Epistemic {
        /// What specific information would reduce this uncertainty?
        can_be_resolved_by: String,
        /// Priority of resolving this gap [0, 1]
        resolution_priority: f64,
    },

    /// Systematic bias — current model/framework may not apply
    /// Example: "This estimate is based on B2B SaaS benchmarks; we're B2C"
    ModelBias {
        /// What is the suspected bias direction?
        bias_direction: BiasDirection,
        /// Why might the current model be wrong here?
        rationale: String,
    },

    /// Multiple valid interpretations of a claim/requirement
    /// Example: "'Fast' could mean <100ms or <1s depending on context"
    Ambiguity {
        /// The competing interpretations
        interpretations: Vec<String>,
        /// Which interpretation was assumed (if any)
        assumed: Option<String>,
    },

    /// Known ignorance — we don't know what we don't know in this area
    /// Example: "Unknown unknowns in the regulatory landscape for this jurisdiction"
    DeepUncertainty {
        domain: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum BiasDirection {
    Optimistic,  // Likely overestimating performance/ease/speed
    Pessimistic, // Likely underestimating
    Unknown,
}
```

---

## `UncertaintyTag` Struct

Nodes can have multiple uncertainty tags (a claim can be both ambiguous AND have an epistemic gap):

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UncertaintyTag {
    pub tag_id: String,
    pub node_id: String,
    pub uncertainty_type: UncertaintyType,
    /// Severity: how much does this uncertainty affect the node's usefulness? [0, 1]
    pub severity: f64,
    /// Has the owning agent acknowledged this uncertainty?
    pub acknowledged: bool,
    /// Optional: what action to take to resolve (for Epistemic/Ambiguity)
    pub resolution_action: Option<String>,
    pub created_at: String,
}
```

Add `uncertainty_tags: Vec<UncertaintyTag>` to `DeliberationSession`.

---

## Confidence Score Adjustment

Uncertainty tags modify the node's effective confidence:

```rust
fn apply_uncertainty_penalty(
    base_confidence: f64,
    tags: &[UncertaintyTag],
) -> f64 {
    let total_penalty: f64 = tags.iter().map(|tag| {
        match &tag.uncertainty_type {
            UncertaintyType::Aleatory { variance } => {
                // Aleatory: penalty proportional to variance
                tag.severity * variance * 0.15
            },
            UncertaintyType::Epistemic { resolution_priority, .. } => {
                // Epistemic: high priority gaps penalize more (need resolution)
                tag.severity * resolution_priority * 0.20
            },
            UncertaintyType::ModelBias { bias_direction, .. } => {
                // Model bias: always penalize, more if direction is Optimistic
                let direction_factor = match bias_direction {
                    BiasDirection::Optimistic => 1.3,
                    BiasDirection::Pessimistic => 1.0,
                    BiasDirection::Unknown => 1.15,
                };
                tag.severity * 0.20 * direction_factor
            },
            UncertaintyType::Ambiguity { interpretations, .. } => {
                // More interpretations = more penalty
                let count_factor = (interpretations.len() as f64).ln().max(0.0);
                tag.severity * 0.10 * count_factor
            },
            UncertaintyType::DeepUncertainty { .. } => {
                // Deep uncertainty: significant penalty
                tag.severity * 0.25
            },
        }
    }).sum();

    (base_confidence - total_penalty).clamp(0.0, 1.0)
}
```

---

## New Tools

### `tag_uncertainty`

```json
{
  "name": "tag_uncertainty",
  "description": "Tag a reasoning node with a specific type of uncertainty. Unlike a simple confidence score reduction, uncertainty tags explain WHY confidence is reduced and what could be done about it. Multiple tags can be applied to the same node.",
  "parameters": {
    "deliberation_id": "string",
    "node_id": "string",
    "uncertainty_type": "string — 'aleatory' | 'epistemic' | 'model_bias' | 'ambiguity' | 'deep_uncertainty'",
    "severity": "number — How much this uncertainty matters [0,1]",
    "type_params": {
      "aleatory": { "variance": "number" },
      "epistemic": { "can_be_resolved_by": "string", "resolution_priority": "number" },
      "model_bias": { "bias_direction": "'optimistic'|'pessimistic'|'unknown'", "rationale": "string" },
      "ambiguity": { "interpretations": "string[]", "assumed": "string?" },
      "deep_uncertainty": { "domain": "string" }
    },
    "resolution_action": "string? — What action would resolve this uncertainty"
  }
}
```

### `get_uncertainty_inventory`

```json
{
  "name": "get_uncertainty_inventory",
  "description": "List all uncertainty tags in the session, grouped by type. Use to identify where reasoning is weakest and what actions would most improve confidence. Shows which Epistemic gaps can be resolved and which Ambiguities need clarification.",
  "parameters": {
    "deliberation_id": "string",
    "min_severity": "number? — Only show tags above this severity threshold (default: 0.3)"
  }
}
```

---

## Rendering in Audit Report

In `export_reasoning_audit`, uncertainty tags render as:

```
NODE: "Microservices will reduce deployment time"
  Confidence: 0.71 → Effective: 0.58 (after uncertainty penalties)
  ⚠ Uncertainty Tags:
    [EPISTEMIC, severity=0.8] Can be resolved by: "Measure current deployment time baseline"
      Action: Track deployment pipeline duration for 2 weeks
    [MODEL_BIAS, severity=0.5] Direction: Optimistic
      Rationale: Benchmark from AWS re:Invent case study — different org size
```

---

## Summary of Uncertainty Types and Actions

| Type | Reducible? | Action | Example |
|------|-----------|--------|---------|
| Aleatory | No | Acknowledge and build tolerance | "Network latency has ±50ms variance — design accordingly" |
| Epistemic | Yes | Gather specific data | "Need user research to validate assumption" |
| Model Bias | Partially | Use different model/framework | "Apply B2C benchmarks instead of B2B" |
| Ambiguity | Yes | Ask clarifying question | Use T3-3C Socratic engine |
| Deep Uncertainty | Limited | Scenario planning | "Regulatory landscape unknown — plan for multiple scenarios" |

---

## Success Criteria

- [ ] `UncertaintyType` enum with all 5 variants implemented
- [ ] `UncertaintyTag` struct added to session-level collection
- [ ] `tag_uncertainty` tool creates and associates tags with nodes
- [ ] Confidence penalty computed from tag severity and type
- [ ] `get_uncertainty_inventory` returns grouped, filtered tags
- [ ] `export_reasoning_audit` includes uncertainty tags per node
- [ ] Epistemic tags show "can be resolved by" field
- [ ] Ambiguity tags list competing interpretations

---

## References

- Hora, 1996 — "Aleatory and Epistemic Uncertainty in Probability Elicitation" (Reliability Engineering & System Safety, 54(2-3), 217-223)
- Walker et al., 2003 — "Defining Uncertainty: A Conceptual Basis for Uncertainty Management in Model-Based Decision Support" (Integrated Assessment, 4(1), 5-17)
- Murphy, 1973 — "A New Vector Partition of the Probability Score" (Journal of Applied Meteorology)
- Ghahramani, 2015 — "Probabilistic Machine Learning and Artificial Intelligence" (Nature, 521, 452-459)
