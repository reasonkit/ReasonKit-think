# T7-P02: Pipeline Stage — Diverse Framing

**Tier:** 7 — Real Pipeline Stages  
**Priority:** P2  
**Status:** TODO  
**Effort:** Low (1 day)  
**Stage Position:** 2 of 10 in `run_reasonkit_pipeline`  
**Depends on:** T7-P01 (constraints must be mapped to avoid reframing into infeasible space)

---

## Problem Statement

After constraint mapping, the pipeline currently moves directly to expansion with a single framing of the problem. This is the **framing effect** failure mode: the way a problem is stated heavily influences which solutions are considered.

Stage 2 must force multiple alternative framings before any solution generation begins. Different framings activate different solution spaces. What looks like a performance problem may actually be an architecture problem, or a requirements problem, or an organizational problem — depending on how it's framed.

---

## Academic Research

### The Framing Effect (Kahneman & Tversky, 1981)
- "The Framing of Decisions and the Psychology of Choice" (Science, 211(4481), 453-458)
- Identical problems produce different decisions when framed differently
- Gain frame vs. loss frame changes choices dramatically
- **Application:** Deliberate re-framing surfaces different solution spaces

### Design Thinking: Problem Reframing (IDEO, 2015)
- "HMW" (How Might We) reframing technique: recast constraints as opportunities
- "We can't do X" → "How might we achieve the goal without X?"
- **Application:** HMW transformations as one of the framing strategies

### Perspective Taking in Cognitive Science (Galinsky & Moskowitz, 2000)
- Taking another party's perspective activates different cognitive schemas
- Stakeholder perspective reframing reveals value conflicts and tradeoffs
- **Application:** Stakeholder framing ("from the user's perspective...", "from the ops team's perspective...")

### First Principles Reframing (Musk, popularized)
- Strip away analogy and ask: what is fundamentally true here? What must the solution do?
- **Application:** One of the 6 framing lenses is First Principles

---

## Stage Implementation

### 6 Framing Lenses

```rust
pub enum FramingLens {
    /// How does this look to each stakeholder?
    Stakeholder { stakeholders: Vec<String> },

    /// What is the first-principles formulation?
    FirstPrinciples,

    /// Invert the problem: what would make this *worse*?
    Inversion,

    /// "How Might We" — reframe constraints as design opportunities
    HowMightWe,

    /// Systems thinking: what system does this problem belong to?
    SystemsThinking,

    /// Temporal: what does this look like from past/present/future perspectives?
    Temporal,
}
```

### Frame Generation for Each Lens

```rust
fn generate_frames(
    problem: &str,
    constraints: &[Constraint],
    lenses: &[FramingLens],
) -> Vec<ReasoningFrame> {
    lenses.iter().map(|lens| {
        let frame_content = match lens {
            FramingLens::Stakeholder { stakeholders } => {
                format!(
                    "Stakeholder perspective: From the perspective of [{}], the core problem is: {}",
                    stakeholders.join(", "),
                    problem
                )
            },
            FramingLens::FirstPrinciples => {
                format!(
                    "First Principles: Strip away all assumptions. Fundamentally, what MUST a solution do? \
                     The bare minimum requirement is: {}",
                    extract_core_requirement(problem)
                )
            },
            FramingLens::Inversion => {
                format!(
                    "Inversion (Opposite Problem): What would make this situation WORSE? \
                     Avoid those conditions. The inverted problem is: what NOT to do given: {}",
                    problem
                )
            },
            FramingLens::HowMightWe => {
                let constraint_text = constraints.iter()
                    .filter(|c| matches!(c.kind, ConstraintKind::Hard))
                    .map(|c| format!("HMW: {}", reframe_as_hmw(&c.text)))
                    .collect::<Vec<_>>()
                    .join("\n");
                format!("How Might We reframes:\n{}", constraint_text)
            },
            FramingLens::SystemsThinking => {
                format!(
                    "Systems Thinking: This problem is part of a larger system. \
                     What upstream causes drive it? What downstream effects does it create? \
                     System view of: {}",
                    problem
                )
            },
            FramingLens::Temporal => {
                format!(
                    "Temporal framing: How did this become a problem (past)? \
                     What does the current state actually require (present)? \
                     What will matter in 1 year / 5 years (future)? \
                     Applied to: {}",
                    problem
                )
            },
        };

        ReasoningFrame {
            lens: lens.clone(),
            frame_content,
            activates_constraints: find_relevant_constraints(constraints, &frame_content),
        }
    }).collect()
}
```

---

## `ReasoningFrame` Struct

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReasoningFrame {
    pub frame_id: String,
    pub lens: FramingLens,
    pub frame_content: String,
    /// Which constraints are activated by this framing?
    pub activates_constraints: Vec<String>,  // constraint node_ids
    /// Was this frame selected as a primary framing for expansion?
    pub selected: bool,
}
```

Add `frames: Vec<ReasoningFrame>` to `DeliberationSession`.

---

## Stage 2 Output

```rust
PipelineStage::DiverseFraming => {
    let constraints = session.get_constraint_nodes();
    let problem = session.root_intent.clone();

    let lenses = vec![
        FramingLens::FirstPrinciples,
        FramingLens::Inversion,
        FramingLens::HowMightWe,
        FramingLens::SystemsThinking,
        FramingLens::Temporal,
        FramingLens::Stakeholder {
            stakeholders: infer_stakeholders_from_problem(&problem),
        },
    ];

    let frames = generate_frames(&problem, &constraints, &lenses);

    // Create a node for each frame
    for frame in &frames {
        let node_id = session.add_node(DeliberationNode {
            content: frame.frame_content.clone(),
            tags: vec![
                "stage:diverse_framing".to_string(),
                format!("framing_lens:{}", lens_name(&frame.lens)),
            ],
            confidence_score: 0.7,  // All frames start equal
            ..Default::default()
        });

        // Link frame to root problem
        session.add_edge(ThoughtEdge {
            from: node_id,
            to: session.root_node_id.clone(),
            edge_type: EdgeType::Contextualizes,  // T5-5A
            weight: 0.8,
            ..Default::default()
        });
    }

    PipelineStageOutput {
        stage: PipelineStage::DiverseFraming,
        nodes_created: frames.len(),
        summary: format!("Generated {} alternative framings via: {}", 
            frames.len(),
            lenses.iter().map(lens_name).collect::<Vec<_>>().join(", ")),
        ..Default::default()
    }
}
```

---

## Gate: Framing Diversity Check

Warn if all frames converge on same interpretation:

```rust
fn framing_diversity_gate(frames: &[ReasoningFrame]) -> GateResult {
    // Simple heuristic: if all frames share > 70% vocabulary overlap, warn
    let overlap = compute_avg_pairwise_overlap(frames);
    if overlap > 0.70 {
        GateResult::Warning("Frames are too similar — problem may be over-constrained or too narrow")
    } else {
        GateResult::Pass
    }
}
```

---

## Success Criteria

- [ ] All 6 framing lenses implemented
- [ ] `generate_frames` creates one frame per lens from root problem + constraints
- [ ] Frame nodes created with `stage:diverse_framing` tag and `Contextualizes` edges
- [ ] `ReasoningFrame` struct tracks lens and activated constraints
- [ ] Framing diversity gate warns on low-diversity output
- [ ] `export_reasoning_audit` shows 6 frames with their lens labels
- [ ] HMW frames use hard constraints from Stage 1 output

---

## References

- Kahneman & Tversky, 1981 — "The Framing of Decisions and the Psychology of Choice" (Science)
- IDEO Design Thinking Toolkit, 2015 — "How Might We" technique
- Galinsky & Moskowitz, 2000 — "Perspective-Taking: Decreasing Stereotype Expression" (JPSP 78(4))
- Forrester, 1968 — "Industrial Dynamics" (MIT Press) — Systems thinking foundation
