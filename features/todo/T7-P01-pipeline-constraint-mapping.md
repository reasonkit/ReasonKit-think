# T7-P01: Pipeline Stage — Constraint Mapping

**Tier:** 7 — Real Pipeline Stages  
**Priority:** P2 (Pipeline stages directly make existing tools non-fake)  
**Status:** TODO  
**Effort:** Low (1 day per stage)  
**Stage Position:** 1 of 10 in `run_reasonkit_pipeline`

---

## Problem Statement

The first stage of `run_reasonkit_pipeline` currently does nothing beyond adding a tag `stage:constraint_mapping` to the starting node. There is no actual constraint extraction, no structured constraint representation, and no validation that constraints have been identified before proceeding.

Without real constraint mapping, all subsequent reasoning operates without understanding:
- What is non-negotiable (hard constraints)?
- What has preferences attached (soft constraints)?
- What are we assuming but haven't stated?
- What don't we know yet?

This makes later stages reason without boundaries — the agent may solve the wrong problem or propose solutions that violate constraints it never surfaced.

---

## Academic Research

### Constraint Satisfaction Problems (Dechter, 2003)
- "Constraint Processing" — Morgan Kaufmann
- Constraints are conditions that any valid solution must satisfy
- Hard constraints: must not be violated (e.g., memory budget, regulatory requirements)
- Soft constraints: preferences (e.g., prefer Rust over Python, prefer under 100ms latency)

### ReasonKit Skill: Constraint Mapping
- The `constraint-mapping` skill in the ReasonKit skill library does exactly this for strategic/architectural problems
- Key insight: distinguishing hard from soft constraints early prevents wasted reasoning
- "Stop optimizing the wrong problem" — constraints define the problem's feasible region

### Specification by Constraints (Dershowitz & Plaisted, 1988)
- Constraints bound the solution space before search begins
- Better constraint extraction → faster, more focused deliberation

---

## Stage Implementation

### What This Stage MUST Do

```rust
PipelineStage::ConstraintMapping => {
    // 1. Parse the session's root/intent node for constraint signals
    let intent = session.get_root_node_content();
    let constraints = extract_constraints_from_text(&intent);

    // 2. Create structured constraint nodes
    for constraint in &constraints {
        let content = match &constraint.kind {
            ConstraintKind::Hard => format!("[HARD CONSTRAINT] {}", constraint.text),
            ConstraintKind::Soft => format!("[SOFT CONSTRAINT] {}", constraint.text),
            ConstraintKind::Assumption => format!("[ASSUMPTION] {}", constraint.text),
            ConstraintKind::Unknown => format!("[OPEN QUESTION] {}", constraint.text),
        };

        let node_id = session.add_node(DeliberationNode {
            content,
            tags: vec![
                "stage:constraint_mapping".to_string(),
                format!("constraint_kind:{}", constraint.kind.as_str()),
            ],
            confidence_score: match constraint.kind {
                ConstraintKind::Hard => 1.0,        // Hard constraints are certain
                ConstraintKind::Soft => 0.7,
                ConstraintKind::Assumption => 0.5,  // Unverified
                ConstraintKind::Unknown => 0.3,
            },
            ..Default::default()
        });

        // 3. Link constraints back to root intent
        session.add_edge(ThoughtEdge {
            from: node_id,
            to: session.root_node_id.clone(),
            edge_type: EdgeType::DependsOn,
            weight: 1.0,
            rationale: Some("This constraint bounds the root problem".to_string()),
            ..Default::default()
        });
    }

    // 4. Surface assumptions as Epistemic uncertainty tags (T4-4B integration)
    for assumption_node in constraint_nodes_of_kind(ConstraintKind::Assumption) {
        session.add_uncertainty_tag(UncertaintyTag {
            node_id: assumption_node.clone(),
            uncertainty_type: UncertaintyType::Epistemic {
                can_be_resolved_by: "Validate or reject this assumption before proceeding".to_string(),
                resolution_priority: 0.8,
            },
            severity: 0.6,
            ..Default::default()
        });
    }

    // 5. Stage output: constraint inventory
    PipelineStageOutput {
        stage: PipelineStage::ConstraintMapping,
        nodes_created: constraints.len(),
        summary: format!(
            "Mapped {} constraints: {} hard, {} soft, {} assumptions, {} open",
            constraints.len(),
            constraints.iter().filter(|c| matches!(c.kind, ConstraintKind::Hard)).count(),
            constraints.iter().filter(|c| matches!(c.kind, ConstraintKind::Soft)).count(),
            constraints.iter().filter(|c| matches!(c.kind, ConstraintKind::Assumption)).count(),
            constraints.iter().filter(|c| matches!(c.kind, ConstraintKind::Unknown)).count(),
        ),
        ..Default::default()
    }
}
```

---

## Constraint Extraction Heuristics

Without LLM backing (agent-mode), use text patterns to identify constraints:

```rust
fn extract_constraints_from_text(text: &str) -> Vec<Constraint> {
    let mut constraints = Vec::new();

    // Hard constraint patterns
    let hard_patterns = [
        r"must\s+not?", r"cannot", r"prohibited", r"required", r"mandatory",
        r"never", r"always", r"shall\s+not?", r"no\s+more\s+than", r"must\s+be",
    ];

    // Soft constraint patterns
    let soft_patterns = [
        r"prefer", r"should", r"ideally", r"try\s+to", r"aim\s+for",
        r"as\s+much\s+as\s+possible", r"where\s+possible", r"desirable",
    ];

    // Assumption patterns
    let assumption_patterns = [
        r"assume", r"assuming", r"given\s+that", r"presuppose",
        r"take\s+for\s+granted", r"if\s+we\s+assume",
    ];

    // Unknown/question patterns
    let unknown_patterns = [
        r"unknown", r"unclear", r"\?", r"to\s+be\s+determined", r"TBD",
        r"need\s+to\s+verify", r"not\s+sure",
    ];

    // Sentence-level extraction with regex matching
    for sentence in split_sentences(text) {
        let kind = if matches_any(&sentence, &hard_patterns) {
            ConstraintKind::Hard
        } else if matches_any(&sentence, &soft_patterns) {
            ConstraintKind::Soft
        } else if matches_any(&sentence, &assumption_patterns) {
            ConstraintKind::Assumption
        } else if matches_any(&sentence, &unknown_patterns) {
            ConstraintKind::Unknown
        } else {
            continue;
        };

        constraints.push(Constraint {
            text: sentence.trim().to_string(),
            kind,
            source: ConstraintSource::AutoExtracted,
        });
    }

    constraints
}
```

---

## `ConstraintKind` and `Constraint` Types

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Constraint {
    pub text: String,
    pub kind: ConstraintKind,
    pub source: ConstraintSource,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ConstraintKind {
    Hard,       // Non-negotiable
    Soft,       // Preference
    Assumption, // Unstated fact that needs verification
    Unknown,    // Known unknown — needs resolution before proceeding
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ConstraintSource {
    AutoExtracted,  // From text parsing
    AgentProvided,  // Explicitly added by reasoning agent
    Inferred,       // Inferred from context
}
```

---

## Pipeline Gate: Constraint Readiness

Before advancing to stage 2 (Diverse Framing), check:

```rust
fn constraint_mapping_gate(session: &DeliberationSession) -> GateResult {
    let hard_constraints = session.nodes.iter()
        .filter(|n| n.tags.contains(&"constraint_kind:hard".to_string()))
        .count();

    let unknown_constraints = session.nodes.iter()
        .filter(|n| n.tags.contains(&"constraint_kind:unknown".to_string()))
        .count();

    if hard_constraints == 0 {
        // Warn: no hard constraints found — is the problem actually bounded?
        GateResult::Warning("No hard constraints identified. Reasoning may be unbounded.")
    } else if unknown_constraints >= 3 {
        GateResult::Warning(
            format!("{} unknown constraints — consider resolving before expanding", unknown_constraints)
        )
    } else {
        GateResult::Pass
    }
}
```

---

## Success Criteria

- [ ] `extract_constraints_from_text` parses hard/soft/assumption/unknown patterns
- [ ] Stage creates structured constraint nodes with appropriate confidence scores
- [ ] Hard constraints get `confidence_score: 1.0` (non-negotiable by definition)
- [ ] Assumption nodes get Epistemic uncertainty tags (T4-4B)
- [ ] `DependsOn` edges link constraint nodes to root problem
- [ ] Pipeline gate warns if no hard constraints found
- [ ] Stage output includes constraint inventory summary
- [ ] `export_reasoning_audit` displays constraint inventory in stage 1 section

---

## References

- Dechter, 2003 — "Constraint Processing" (Morgan Kaufmann)
- Dershowitz & Plaisted, 1988 — "Rewriting and Equational Reasoning" (in Handbook of Logic in AI)
- ReasonKit constraint-mapping skill documentation
