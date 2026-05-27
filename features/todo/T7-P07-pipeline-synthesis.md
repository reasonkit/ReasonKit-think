# T7-P07: Pipeline Stage — Synthesis

**Tier:** 7 — Real Pipeline Stages  
**Priority:** P2  
**Status:** TODO  
**Effort:** Low (1 day)  
**Stage Position:** 7 of 10 in `run_reasonkit_pipeline`

---

## Problem Statement

After adversarial challenge, the pipeline has: constraints, multiple framings, competing hypotheses, evidence, a tradeoff matrix, and adversarial challenges with responses. Now it needs to **synthesize** these into a coherent, integrated position.

The current `distill_thought_cluster` tool takes a cluster of nodes and attempts distillation — but it has no structured synthesis protocol, no handling of concessions from adversarial review, and no mechanism to incorporate multiple evidence streams into a unified position. Stage 7 provides that structure.

---

## Core Concept: Structured Synthesis

Synthesis is NOT just picking the winner from the tradeoff matrix. It involves:

1. **Position statement** — the central claim that survived analysis
2. **Incorporated concessions** — what the adversarial challenge forced the position to acknowledge
3. **Scope boundaries** — what the position explicitly does NOT cover
4. **Key dependencies** — what must be true for this conclusion to hold
5. **Remaining uncertainty** — what we still don't know

This maps to the Toulmin model: Claim + Data + Warrant + Qualifier + Rebuttal acknowledgment.

---

## `SynthesisOutput` Struct

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SynthesisOutput {
    pub synthesis_id: String,
    pub session_id: String,

    /// The central position/recommendation
    pub position_statement: String,

    /// Evidence-backed reasons for this position
    pub key_reasons: Vec<String>,

    /// What the adversarial challenge forced us to acknowledge
    pub concessions: Vec<String>,

    /// Explicit scope: what this conclusion does NOT cover
    pub scope_boundaries: Vec<String>,

    /// Hard dependencies: what must be true for this to hold
    pub key_dependencies: Vec<String>,

    /// Remaining open questions
    pub remaining_uncertainty: Vec<String>,

    /// Confidence in this synthesis [0, 1]
    pub synthesis_confidence: f64,

    /// DAG node ID of the synthesis summary node
    pub node_id: String,
}
```

---

## Stage 7 Pipeline Implementation

```rust
PipelineStage::Synthesis => {
    // 1. Get frontrunner (after adversarial review)
    let frontrunner = session.get_post_adversarial_leader()?;
    let frontrunner_node = session.find_node_by_id(&frontrunner)?;

    // 2. Gather incorporated concessions from adversarial review
    let concessions: Vec<String> = session.get_adversarial_challenges()
        .iter()
        .filter(|c| matches!(c.status, ChallengeStatus::Accepted) || 
                    matches!(c.status, ChallengeStatus::Resolved))
        .filter_map(|c| {
            session.get_resolved_challenge(&c.challenge_id)
                .map(|r| match r.resolution_type {
                    ResolutionType::Acknowledged => 
                        format!("Acknowledged: {}", r.resolution_content),
                    ResolutionType::ScopeNarrowed => 
                        format!("Scope narrowed: {}", r.resolution_content),
                    ResolutionType::Conceded => 
                        format!("Conceded: {}", r.resolution_content),
                    _ => String::new(),
                })
        })
        .filter(|s| !s.is_empty())
        .collect();

    // 3. Extract key dependencies from DependsOn edges
    let dependencies: Vec<String> = session.edges.iter()
        .filter(|e| e.to == frontrunner_node.node_id && 
                    matches!(e.edge_type, EdgeType::DependsOn))
        .filter_map(|e| session.get_node(&e.from).ok())
        .map(|n| truncate(&n.content, 150))
        .collect();

    // 4. Extract remaining uncertainty from open Epistemic tags
    let uncertainty: Vec<String> = session.uncertainty_tags.iter()
        .filter(|t| !t.acknowledged)
        .filter(|t| matches!(t.uncertainty_type, UncertaintyType::Epistemic { .. }))
        .map(|t| {
            if let UncertaintyType::Epistemic { can_be_resolved_by, .. } = &t.uncertainty_type {
                format!("Open: {}", can_be_resolved_by)
            } else { String::new() }
        })
        .filter(|s| !s.is_empty())
        .collect();

    // 5. Scope boundaries from resolved adversarial challenges
    let scope_boundaries: Vec<String> = session.get_adversarial_challenges()
        .iter()
        .filter_map(|c| session.get_resolved_challenge(&c.challenge_id))
        .filter(|r| matches!(r.resolution_type, ResolutionType::ScopeNarrowed))
        .map(|r| format!("Out of scope: {}", r.resolution_content))
        .collect();

    // 6. Build synthesis output
    let synthesis = SynthesisOutput {
        synthesis_id: new_id(),
        session_id: session.session_id.clone(),
        position_statement: frontrunner_node.content.clone(),
        key_reasons: extract_support_reasons(&session, &frontrunner_node),
        concessions,
        scope_boundaries,
        key_dependencies: dependencies,
        remaining_uncertainty: uncertainty,
        synthesis_confidence: frontrunner_node.confidence_score,
        node_id: String::new(),  // filled after node creation
    };

    // 7. Create synthesis summary node
    let content = format_synthesis_as_text(&synthesis);
    let node_id = session.add_node(DeliberationNode {
        content,
        tags: vec!["stage:synthesis".to_string(), "synthesis_summary".to_string()],
        confidence_score: synthesis.synthesis_confidence,
        ..Default::default()
    });

    // Link to frontrunner
    session.add_edge(ThoughtEdge {
        from: node_id.clone(),
        to: frontrunner_node.node_id.clone(),
        edge_type: EdgeType::Supports,
        weight: 1.0,
        ..Default::default()
    });

    session.synthesis_output = Some(synthesis);

    PipelineStageOutput {
        stage: PipelineStage::Synthesis,
        nodes_created: 1,
        summary: format!("Synthesis complete: {} concessions, {} scope limits, {} open uncertainties",
            session.synthesis_output.as_ref().unwrap().concessions.len(),
            session.synthesis_output.as_ref().unwrap().scope_boundaries.len(),
            session.synthesis_output.as_ref().unwrap().remaining_uncertainty.len()),
        ..Default::default()
    }
}
```

---

## Synthesis Text Format

The synthesis node content renders as:

```
SYNTHESIS:
Position: [position_statement]

Key Reasons:
• [reason 1]
• [reason 2]
• [reason 3]

Concessions (from adversarial review):
• [concession 1]
• [concession 2]

Scope: This conclusion applies to [X] but NOT to [Y, Z]

Dependencies: This conclusion requires:
• [dependency 1]
• [dependency 2]

Remaining Uncertainty:
• [open question 1]

Confidence: 0.78
```

---

## Success Criteria

- [ ] `SynthesisOutput` struct captures all 6 synthesis components
- [ ] Concessions automatically extracted from resolved adversarial challenges
- [ ] Scope boundaries extracted from `ScopeNarrowed` resolutions
- [ ] Key dependencies from `DependsOn` edges to frontrunner
- [ ] Remaining uncertainty from unacknowledged Epistemic tags
- [ ] Synthesis node created with structured text format
- [ ] `Supports` edge from synthesis node to frontrunner
- [ ] `export_reasoning_audit` renders full synthesis structure

---

## References

- Toulmin, 1958 — "The Uses of Argument" — Claim + Data + Warrant + Qualifier + Rebuttal
- Perelman & Olbrechts-Tyteca, 1958 — "The New Rhetoric: A Treatise on Argumentation"
- Dialectical synthesis in Hegelian tradition — thesis + antithesis → synthesis
