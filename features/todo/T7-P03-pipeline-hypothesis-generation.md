# T7-P03: Pipeline Stage — Hypothesis Generation

**Tier:** 7 — Real Pipeline Stages  
**Priority:** P2  
**Status:** TODO  
**Effort:** Low (1 day)  
**Stage Position:** 3 of 10 in `run_reasonkit_pipeline`  
**Depends on:** T7-P01 (constraints), T7-P02 (framings define generation space)

---

## Problem Statement

Currently, `run_reasonkit_pipeline` skips directly from the initial node to expansion without generating distinct, testable hypotheses. The result is that "expansion" produces loosely related thoughts without a clear structure for later evaluation.

Hypothesis generation is the scientifically grounded alternative: each hypothesis is a **specific, falsifiable claim** about the problem's solution. Multiple competing hypotheses are generated in parallel before any are elaborated. This mirrors the scientific method and prevents premature commitment to a single solution path.

---

## Academic Research

### Hypothesis-Driven Development (in software: Gothelf & Seiden, 2013)
- "Lean UX: Applying Lean Principles to Improve User Experience"
- Template: "We believe [this solution] for [this problem] will achieve [this outcome]"
- **Application:** Structured hypothesis templates for different problem types

### Multiple Working Hypotheses (Chamberlin, 1890)
- "The Method of Multiple Working Hypotheses" (Science, 15(366), 92-96)
- Scientists should cultivate multiple hypotheses simultaneously, not commit prematurely
- Each hypothesis is explored with equal rigor until evidence eliminates some
- **Application:** Pipeline generates 3–7 hypotheses simultaneously before expansion

### Rival Hypotheses (Heuer, 1999)
- "Psychology of Intelligence Analysis" — CIA methodology
- Analysis of Competing Hypotheses (ACH): score each hypothesis against each piece of evidence
- **Application:** `hypothesis_rivalry` — hypotheses compete for evidential support throughout pipeline

---

## Hypothesis Templates by Problem Category

```rust
fn generate_hypothesis_templates(
    problem: &str,
    category: &ProblemCategory,
    frames: &[ReasoningFrame],
) -> Vec<HypothesisCandidate> {
    let templates = match category {
        ProblemCategory::TechnicalArchitecture => vec![
            "The primary bottleneck is [component X] — replacing it with [Y] achieves [goal]",
            "The problem is a mismatch between [layer A] and [layer B] — solving by [approach]",
            "Current approach is [X]; a fundamentally different approach [Y] solves the problem",
        ],
        ProblemCategory::ProductDecision => vec![
            "Users need [X] because [root cause] — solution that addresses root cause: [Y]",
            "The constraint [Z] is artificial — removing it enables [outcome]",
            "Tradeoff is between [A] and [B]; optimize for [A] because [rationale]",
        ],
        ProblemCategory::RootCauseAnalysis => vec![
            "The observable symptom [S] is caused by [root cause R] via mechanism [M]",
            "The problem has multiple interacting causes: [C1] + [C2] = [symptom]",
            "The cause is [X] NOT [Y] — evidence that distinguishes them: [Z]",
        ],
        ProblemCategory::Comparison => vec![
            "Option A is superior for [criterion 1, 2] despite being inferior on [criterion 3]",
            "No single winner — optimal choice depends on [key variable]",
            "Both options fail on [critical criterion] — a third option is needed",
        ],
        _ => vec![
            "The solution is [X] because [evidence 1, 2, 3]",
            "The conventional approach [Y] fails because [reason]; better: [Z]",
            "The constraints allow only [N] viable approaches; best is [chosen] because [why]",
        ],
    };

    // Generate one candidate per template + one per distinct framing
    let mut candidates: Vec<HypothesisCandidate> = templates.iter().enumerate().map(|(i, template)| {
        HypothesisCandidate {
            hypothesis_id: format!("hyp-{:02}", i + 1),
            template: template.to_string(),
            content: fill_template(template, problem),
            source: HypothesisSource::Template,
            initial_plausibility: 0.5,  // All start equal — evidence decides
            ..Default::default()
        }
    }).collect();

    // Add framing-derived hypotheses
    for frame in frames.iter().take(3) {
        candidates.push(HypothesisCandidate {
            hypothesis_id: format!("hyp-frame-{}", lens_name(&frame.lens)),
            content: format!("Through {} framing: {}", lens_name(&frame.lens), frame.frame_content),
            source: HypothesisSource::Framing(lens_name(&frame.lens).to_string()),
            initial_plausibility: 0.5,
            ..Default::default()
        });
    }

    candidates
}
```

---

## `HypothesisCandidate` Struct

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HypothesisCandidate {
    pub hypothesis_id: String,
    pub content: String,
    pub template: String,

    /// How was this hypothesis generated?
    pub source: HypothesisSource,

    /// Initial plausibility before evidence [0, 1] — default 0.5 (no prior)
    pub initial_plausibility: f64,

    /// Pieces of evidence supporting this hypothesis
    pub supporting_evidence: Vec<String>,

    /// Pieces of evidence against this hypothesis
    pub contradicting_evidence: Vec<String>,

    /// Was this hypothesis selected for full elaboration in later stages?
    pub selected_for_expansion: bool,

    /// Was this hypothesis eliminated? If so, why?
    pub eliminated: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HypothesisSource {
    Template,
    Framing(String),   // Which framing lens generated this
    Agent,             // Directly submitted by reasoning agent
    Adversarial,       // Generated as counter-hypothesis by adversarial mode
}
```

---

## Stage 3 Pipeline Output

```rust
PipelineStage::HypothesisGeneration => {
    let constraints = session.get_constraint_nodes();
    let frames = &session.frames;
    let category = &session.problem_category;
    let problem = &session.root_intent;

    let hypotheses = generate_hypothesis_templates(problem, category, frames);

    // Create a node per hypothesis
    for hyp in &hypotheses {
        let node_id = session.add_node(DeliberationNode {
            content: hyp.content.clone(),
            tags: vec![
                "stage:hypothesis_generation".to_string(),
                format!("hypothesis_id:{}", hyp.hypothesis_id),
                format!("hyp_source:{}", source_name(&hyp.source)),
            ],
            confidence_score: hyp.initial_plausibility,
            ..Default::default()
        });

        // Hypothesis nodes link to the root problem
        session.add_edge(ThoughtEdge {
            from: node_id,
            to: session.root_node_id.clone(),
            edge_type: EdgeType::Supports,  // Hypothesis as candidate explanation
            weight: 0.5,
            ..Default::default()
        });

        // If from a specific framing, link to that frame node too
        if let HypothesisSource::Framing(_) = &hyp.source {
            if let Some(frame_node) = session.find_node_by_tag(&format!("framing_lens:{}", source_name(&hyp.source))) {
                session.add_edge(ThoughtEdge {
                    from: frame_node,
                    to: node_id,
                    edge_type: EdgeType::Exemplifies,
                    weight: 0.8,
                    ..Default::default()
                });
            }
        }
    }

    PipelineStageOutput {
        stage: PipelineStage::HypothesisGeneration,
        nodes_created: hypotheses.len(),
        summary: format!("{} hypotheses generated ({} from templates, {} from framings)",
            hypotheses.len(),
            hypotheses.iter().filter(|h| matches!(h.source, HypothesisSource::Template)).count(),
            hypotheses.iter().filter(|h| matches!(h.source, HypothesisSource::Framing(_))).count(),
        ),
        ..Default::default()
    }
}
```

---

## Hypothesis Selection Gate

Before moving to Stage 4, all hypotheses with plausibility > 0 should remain in play (elimination happens in Stage 6). But warn if:

```rust
fn hypothesis_gate(hypotheses: &[HypothesisCandidate]) -> GateResult {
    if hypotheses.len() < 2 {
        GateResult::Warning("Only 1 hypothesis — single-hypothesis reasoning is prone to confirmation bias")
    } else if hypotheses.len() > 10 {
        GateResult::Warning("More than 10 hypotheses — consider pruning before elaboration")
    } else {
        GateResult::Pass
    }
}
```

---

## Success Criteria

- [ ] `HypothesisCandidate` struct with source, plausibility, evidence fields
- [ ] Template generation maps to 5+ problem category types
- [ ] Framing-derived hypotheses created from Stage 2 output
- [ ] `Supports` edges link hypotheses to root problem
- [ ] `Exemplifies` edges link framings to their derived hypotheses
- [ ] Hypothesis nodes tagged with `stage:hypothesis_generation` and `hypothesis_id:*`
- [ ] Gate warns on 1 hypothesis (confirmation bias risk) and > 10 (proliferation)
- [ ] `export_reasoning_audit` lists all hypotheses with their sources

---

## References

- Chamberlin, 1890 — "The Method of Multiple Working Hypotheses" (Science 15(366), 92-96)
- Gothelf & Seiden, 2013 — "Lean UX: Applying Lean Principles to Improve User Experience"
- Heuer, 1999 — "Psychology of Intelligence Analysis" — CIA internal publication (declassified)
- Platt, 1964 — "Strong Inference" (Science, 146(3642), 347-353)
