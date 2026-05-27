# T7-P06: Pipeline Stage — Adversarial Challenge

**Tier:** 7 — Real Pipeline Stages  
**Priority:** P2  
**Status:** TODO  
**Effort:** Low (1 day) — integration with T3-3B  
**Stage Position:** 6 of 10 in `run_reasonkit_pipeline`

---

## Problem Statement

After tradeoff analysis selects a leading candidate, that candidate has never faced a serious challenge. Stage 6 applies the adversarial deliberation engine (T3-3B) as a mandatory pipeline checkpoint: **before any conclusion is considered viable, it must survive red-team review.**

This stage integrates the adversarial session infrastructure with the pipeline's leading hypothesis. It is not a full adversarial session — it is a focused challenge round targeting the pipeline's frontrunner.

---

## Stage Design

### What This Stage Does

1. **Identify the frontrunner** — the hypothesis/option with highest tradeoff matrix score (Stage 5)
2. **Generate targeted challenges** — for each evaluation criterion, ask "what is the strongest argument that this scores lower than we think?"
3. **Score challenges** — only challenges above `steelman_threshold` (0.60 default) are logged
4. **Flag for response** — challenges become `unresolved_challenges` in the pipeline state
5. **Block advancement** — by default, Stage 7 requires at least 1 response per high-severity challenge

---

## Stage Implementation

```rust
PipelineStage::AdversarialChallenge => {
    let matrix = session.tradeoff_matrix.as_ref()
        .ok_or(ThinkError::PipelineError("No tradeoff matrix — run Stage 5 first"))?;

    // Identify frontrunner
    let frontrunner = matrix.recommendation.as_deref()
        .ok_or(ThinkError::PipelineError("No recommendation from tradeoff analysis"))?;

    let frontrunner_node = session.find_node_by_hypothesis_id(frontrunner)?;

    // Generate systematic challenges
    let challenges = generate_pipeline_challenges(&frontrunner_node, &matrix.criteria);

    let mut challenge_count = 0;

    for challenge in challenges {
        if challenge.estimated_strength >= 0.60 {
            // Create an adversarial node
            let adv_node_id = session.add_node(DeliberationNode {
                content: challenge.content.clone(),
                tags: vec![
                    "stage:adversarial_challenge".to_string(),
                    format!("challenges_hypothesis:{}", frontrunner),
                    format!("challenge_type:{}", challenge.challenge_type_name()),
                ],
                confidence_score: challenge.estimated_strength,
                ..Default::default()
            });

            // ContradictsFatally or Conflicts edge depending on severity
            let edge_type = if challenge.estimated_strength >= 0.85 {
                EdgeType::ContradictsFatally
            } else {
                EdgeType::Conflicts
            };

            session.add_edge(ThoughtEdge {
                from: adv_node_id,
                to: frontrunner_node.node_id.clone(),
                edge_type,
                weight: challenge.estimated_strength,
                rationale: Some(challenge.content.clone()),
                ..Default::default()
            });

            challenge_count += 1;
        }
    }

    // Trigger Bayesian propagation (T4-4A) — challenges reduce frontrunner confidence
    propagate_confidence(store, &session.session_id)?;

    PipelineStageOutput {
        stage: PipelineStage::AdversarialChallenge,
        nodes_created: challenge_count,
        summary: format!("{} challenges generated against frontrunner '{}'",
            challenge_count, truncate(&frontrunner_node.content, 80)),
        ..Default::default()
    }
}
```

---

## Challenge Generation per Criterion

Each evaluation criterion generates one targeted challenge:

```rust
fn generate_pipeline_challenges(
    frontrunner: &DeliberationNode,
    criteria: &[EvaluationCriterion],
) -> Vec<PipelineChallenge> {
    criteria.iter().map(|criterion| {
        let content = format!(
            "[ADVERSARIAL CHALLENGE — {}] The frontrunner's {} score may be overstated. \
             Consider: what specific scenario or data would show that {} performs WORSE \
             than assessed on '{}'? What is the strongest case that this criterion \
             score should be lower?",
            criterion.name.to_uppercase(),
            criterion.name,
            truncate(&frontrunner.content, 80),
            criterion.name,
        );

        let estimated_strength = estimate_challenge_strength_from_criterion(criterion);

        PipelineChallenge {
            criterion_id: criterion.criterion_id.clone(),
            content,
            challenge_type: ChallengeType::ScopeChallenge,
            estimated_strength,
        }
    }).collect()
}

fn estimate_challenge_strength_from_criterion(criterion: &EvaluationCriterion) -> f64 {
    // Criteria with high weight are more worth challenging
    // Criteria from hard constraints carry more adversarial weight
    let base = if criterion.from_constraint { 0.75 } else { 0.60 };
    let weight_bonus = criterion.weight * 0.20;
    (base + weight_bonus).clamp(0.0, 1.0)
}
```

---

## Stage Gate: Challenge Response Requirement

```rust
fn adversarial_gate(session: &DeliberationSession) -> GateResult {
    let high_severity_challenges: Vec<_> = session.get_adversarial_challenges()
        .iter()
        .filter(|c| c.strength_score >= 0.80 && matches!(c.status, ChallengeStatus::Open))
        .collect();

    if high_severity_challenges.is_empty() {
        GateResult::Pass
    } else {
        GateResult::Warning(
            format!("{} high-severity challenges unaddressed — answer via respond_to_challenge before advancing",
                high_severity_challenges.len())
        )
    }
}
```

---

## Frontrunner Confidence After Challenge

If challenges are strong, the frontrunner's propagated confidence drops. This may:
1. Keep the frontrunner as best option (challenges weren't strong enough to close the gap)
2. Elevate a second option that survived challenges better
3. Send the pipeline back for more evidence (if frontrunner drops below 0.55)

```rust
fn post_challenge_recommendation(matrix: &TradeoffMatrix, session: &DeliberationSession) -> PostChallengeResult {
    let frontrunner_confidence = session.get_node_propagated_confidence(&matrix.recommendation.clone().unwrap());

    if frontrunner_confidence >= 0.65 {
        PostChallengeResult::Confirmed { confidence: frontrunner_confidence }
    } else if let Some(next_best) = matrix.get_second_best() {
        let next_confidence = session.get_node_propagated_confidence(next_best);
        if next_confidence > frontrunner_confidence + 0.10 {
            PostChallengeResult::UpsetByChallenge { new_leader: next_best.to_string() }
        } else {
            PostChallengeResult::Weakened { original_leader: matrix.recommendation.clone().unwrap(), confidence: frontrunner_confidence }
        }
    } else {
        PostChallengeResult::RequiresMoreEvidence
    }
}
```

---

## Success Criteria

- [ ] Stage identifies frontrunner from Stage 5 tradeoff matrix
- [ ] One adversarial challenge generated per evaluation criterion
- [ ] Challenges above threshold create adversarial nodes with `Conflicts`/`ContradictsFatally` edges
- [ ] `propagate_confidence` (T4-4A) triggered after challenges added
- [ ] Post-challenge recommendation computed (Confirmed/Upset/Weakened/RequiresMoreEvidence)
- [ ] Gate warns when high-severity challenges are unanswered
- [ ] `respond_to_challenge` (T3-3B) works to address pipeline challenges
- [ ] Audit report shows challenge outcomes for frontrunner

---

## References

- Kahneman, Lovallo, Sibony, 2011 — "Before You Make That Big Decision..." (HBR)
- Klein, 2007 — "Performing a Project Premortem" (HBR)
- T3-3B-adversarial-deliberation.md — full adversarial session design
