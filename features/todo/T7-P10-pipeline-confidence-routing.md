# T7-P10: Pipeline Stage — Confidence Routing

**Tier:** 7 — Real Pipeline Stages  
**Priority:** P2  
**Status:** TODO  
**Effort:** Low (1 day)  
**Stage Position:** 10 of 10 in `run_reasonkit_pipeline`

---

## Problem Statement

The final stage of the pipeline must make a **routing decision** based on the accumulated confidence from all previous stages. Not every session should produce the same type of output — the right output depends on how certain the reasoning actually is.

Currently `consensus_answer` always produces an answer regardless of confidence. A high-confidence session with solid evidence and clean verification deserves a firm recommendation. A low-confidence session with unresolved uncertainties should produce a conditional recommendation or escalate to require more work.

---

## Core Concept: Confidence Tiers

The pipeline's final stage classifies the output into one of 5 tiers:

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ConfidenceTier {
    /// Highly confident conclusion — all stages passed, no critical bias, strong evidence
    /// Output: Firm recommendation with full rationale
    HighConfidence { confidence: f64 },

    /// Good conclusion with acknowledged limitations
    /// Output: Recommendation with explicit caveats
    ModerateWithCaveats {
        confidence: f64,
        caveats: Vec<String>,
    },

    /// Reasonable conclusion but conditional on unverified assumptions
    /// Output: Conditional recommendation ("If X is true, then Y")
    Conditional {
        confidence: f64,
        conditions: Vec<String>,
    },

    /// Multiple plausible conclusions, no clear winner
    /// Output: Scenario analysis — "Under X: do A; Under Y: do B"
    ScenarioDependent {
        scenarios: Vec<Scenario>,
    },

    /// Insufficient basis for a recommendation
    /// Output: Statement of what is known and what must be resolved first
    Inconclusive {
        confidence: f64,
        blocking_uncertainties: Vec<String>,
        next_steps: Vec<String>,
    },
}
```

---

## Confidence Routing Algorithm

```rust
fn route_confidence(session: &DeliberationSession) -> ConfidenceTier {
    let synthesis = session.synthesis_output.as_ref();
    let quality = session.quality_score.unwrap_or(0.0);

    let synthesis_confidence = synthesis
        .map(|s| s.synthesis_confidence)
        .unwrap_or(0.0);

    let propagated_confidence = session.get_synthesis_node_propagated_confidence()
        .unwrap_or(synthesis_confidence);

    // Count blocking factors
    let unresolved_challenges = session.get_adversarial_challenges()
        .iter()
        .filter(|c| matches!(c.status, ChallengeStatus::Open) && c.strength_score >= 0.70)
        .count();

    let critical_uncertainties = session.uncertainty_tags.iter()
        .filter(|t| t.severity >= 0.75 && !t.acknowledged)
        .count();

    let failed_verification = session.has_failed_verification();

    // Routing decision tree
    if failed_verification {
        let blocking = session.get_verification_issues();
        return ConfidenceTier::Inconclusive {
            confidence: propagated_confidence,
            blocking_uncertainties: blocking,
            next_steps: vec![
                "Resolve verification failures before proceeding".to_string(),
                "Add primary evidence sources for failed nodes".to_string(),
            ],
        };
    }

    if unresolved_challenges >= 2 || critical_uncertainties >= 3 {
        let conds = session.get_epistemic_uncertainty_conditions();
        return ConfidenceTier::Conditional {
            confidence: propagated_confidence,
            conditions: conds,
        };
    }

    // Check if multiple hypotheses are within confidence tolerance of each other
    let top_hypotheses = session.get_top_n_hypotheses_by_score(3);
    if top_hypotheses.len() >= 2 {
        let gap = top_hypotheses[0].confidence_score - top_hypotheses[1].confidence_score;
        if gap < 0.10 {
            return ConfidenceTier::ScenarioDependent {
                scenarios: top_hypotheses.iter().map(|h| Scenario {
                    condition: format!("If {}", extract_key_condition(&h.content)),
                    recommendation: truncate(&h.content, 200),
                    confidence: h.confidence_score,
                }).collect(),
            };
        }
    }

    let caveats: Vec<String> = synthesis.map(|s| s.concessions.clone()).unwrap_or_default();

    if propagated_confidence >= 0.80 && quality >= 0.70 && caveats.len() <= 1 {
        ConfidenceTier::HighConfidence { confidence: propagated_confidence }
    } else if propagated_confidence >= 0.65 && quality >= 0.55 {
        ConfidenceTier::ModerateWithCaveats { confidence: propagated_confidence, caveats }
    } else {
        let blocking: Vec<String> = session.uncertainty_tags.iter()
            .filter(|t| t.severity >= 0.6)
            .filter_map(|t| {
                if let UncertaintyType::Epistemic { can_be_resolved_by, .. } = &t.uncertainty_type {
                    Some(can_be_resolved_by.clone())
                } else { None }
            })
            .collect();

        ConfidenceTier::Inconclusive {
            confidence: propagated_confidence,
            blocking_uncertainties: blocking,
            next_steps: vec!["Gather more evidence to resolve epistemic gaps".to_string()],
        }
    }
}
```

---

## Stage 10 Pipeline Output

```rust
PipelineStage::ConfidenceRouting => {
    let tier = route_confidence(session);

    // Format the final answer according to tier
    let final_answer = format_tiered_answer(&tier, session);

    let final_node_id = session.add_node(DeliberationNode {
        content: final_answer.clone(),
        tags: vec![
            "stage:confidence_routing".to_string(),
            format!("confidence_tier:{}", tier_name(&tier)),
            "final_output".to_string(),
        ],
        confidence_score: tier_confidence(&tier),
        ..Default::default()
    });

    // Store as session consensus
    session.consensus_answer = Some(final_answer.clone());
    session.confidence_tier = Some(tier.clone());

    // Persist to solutions.json (T6-6A)
    persist_session_summary(session, &tier)?;

    PipelineStageOutput {
        stage: PipelineStage::ConfidenceRouting,
        nodes_created: 1,
        summary: format!("Tier: {} | Confidence: {:.2} | Process quality: {:.2}",
            tier_name(&tier),
            tier_confidence(&tier),
            session.quality_score.unwrap_or(0.0)),
        ..Default::default()
    }
}
```

---

## Tiered Answer Templates

### `HighConfidence` output:
```
RECOMMENDATION (High Confidence — {confidence:.0}%)

[position_statement]

Supporting reasons:
• [reason 1]
• [reason 2]
• [reason 3]

This conclusion survived adversarial review and multi-source verification.
```

### `ModerateWithCaveats` output:
```
RECOMMENDATION (Moderate Confidence — {confidence:.0}%)

[position_statement]

Caveats:
• [caveat 1]
• [caveat 2]

Consider [caveat] before acting on this recommendation.
```

### `Conditional` output:
```
CONDITIONAL RECOMMENDATION ({confidence:.0}%)

If {condition_1}: {recommendation}
If {condition_2}: consider alternative approach

Verify the conditions before proceeding.
```

### `ScenarioDependent` output:
```
SCENARIO ANALYSIS (No single best answer)

Scenario A ({confidence_a:.0}%): {recommendation_a}
Scenario B ({confidence_b:.0}%): {recommendation_b}

Select based on which scenario applies to your context.
```

### `Inconclusive` output:
```
INCONCLUSIVE — More work required

Current confidence: {confidence:.0}%

Blocking issues:
• {blocking_1}
• {blocking_2}

Recommended next steps:
1. {next_step_1}
2. {next_step_2}
```

---

## Success Criteria

- [ ] `ConfidenceTier` enum with all 5 variants
- [ ] `route_confidence` correctly assigns tier based on synthesis confidence, quality, challenges, uncertainties
- [ ] `HighConfidence` requires: confidence ≥ 0.80, quality ≥ 0.70, ≤ 1 caveat, no failed verification
- [ ] `Conditional` triggered by unresolved epistemic uncertainties
- [ ] `ScenarioDependent` triggered when top 2 hypotheses within 0.10 confidence
- [ ] `Inconclusive` triggered by failed verification or 3+ critical uncertainties
- [ ] Final answer text formatted according to tier template
- [ ] `session.consensus_answer` set from tiered output
- [ ] Session persisted to `solutions.json` (T6-6A) after completion
- [ ] `export_reasoning_audit` shows tier name and confidence prominently

---

## Pipeline Completion

With Stage 10 complete, the full `run_reasonkit_pipeline` sequence is:

```
Stage 1: Constraint Mapping    → Identify hard/soft constraints, assumptions
Stage 2: Diverse Framing       → 6 alternative framings of the problem
Stage 3: Hypothesis Generation → 3-7 competing hypotheses
Stage 4: Evidence Gathering    → Evidence per hypothesis, quality-scored
Stage 5: Tradeoff Analysis     → Multi-criteria decision matrix
Stage 6: Adversarial Challenge → Red-team the frontrunner
Stage 7: Synthesis             → Integrated position with concessions
Stage 8: Verification          → Check reasoning chain integrity
Stage 9: Metacognitive Review  → Detect cognitive biases in the process
Stage 10: Confidence Routing   → Output tier: HighConfidence → Inconclusive
```

This is a **world-class reasoning pipeline** that implements the full research-validated workflow from constraint identification through confidence-calibrated output delivery.

---

## References

- Tetlock & Gardner, 2015 — "Superforecasting: The Art and Science of Prediction" — confidence calibration
- Howard & Abbas, 2015 — "Foundations of Decision Analysis" — decision under uncertainty
- T4-4A, T4-4B — Bayesian confidence and uncertainty quantification (feed into routing)
