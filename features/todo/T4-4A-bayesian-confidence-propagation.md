# T4-4A: Bayesian Confidence Propagation

**Tier:** 4 — Probabilistic Reasoning Layer  
**Priority:** P3  
**Status:** TODO  
**Effort:** Medium (2–3 days)  
**Depends on:** T5-5A (new edge types for propagation direction semantics)

---

## Problem Statement

Every `DeliberationNode` has a `confidence_score: f64` field. Today, those scores are:
1. Computed via `(content_len % 37.0) / 100.0` — meaningless arithmetic
2. **Isolated per-node** — no mechanism exists to propagate confidence across the DAG

If Node A has confidence 0.9 and Node B `depends_on` Node A, what is Node B's confidence? Currently: unrelated. This breaks the fundamental epistemic rule that **downstream conclusions can't be more confident than their upstream premises**.

Bayesian belief propagation fixes this: confidence flows through the DAG, and downstream nodes are automatically constrained by their upstream dependencies.

---

## Academic Research

### Bayesian Networks (Pearl, 1988)
- **Book:** "Probabilistic Reasoning in Intelligent Systems: Networks of Plausible Inference"
- Bayesian networks are DAGs where each node has a conditional probability table
- Belief propagation (message passing) updates all node probabilities when any evidence changes
- **Application:** The deliberation DAG IS a Bayesian network; we formalize it as such

### The Conjunction Fallacy (Tversky & Kahneman, 1983)
- Humans systematically believe P(A and B) > P(A) — logically impossible
- Root cause: failing to recognize that dependent claims compound uncertainty
- **Application:** Bayesian propagation prevents this; `depends_on` chains reduce confidence

### Calibration Research (Tetlock, 2005)
- **Book:** "Expert Political Judgment" 
- Well-calibrated forecasters know when they're more/less certain
- Superforecasters explicitly track confidence and update via Bayes
- **Application:** `BayesianBelief` struct tracks prior, likelihood, and posterior separately

### Propagation in Argument Graphs (Pollock, 1995)
- "Cognitive Carpentry" — formal treatment of argument defeat and undercutting
- An undercutter doesn't attack a claim's content; it attacks the warrant (justification)
- **Application:** `conflicts` edges reduce posterior without touching the claim content

---

## Core Architecture

### `BayesianBelief` Struct

Replaces or augments the raw `confidence_score: f64`:

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BayesianBelief {
    /// Prior: initial confidence before considering graph context
    /// Set by agent or scoring rubric
    pub prior: f64,   // [0, 1]

    /// Likelihood: P(evidence | node is correct)
    /// How well does the available evidence predict this node being true?
    pub likelihood: f64,  // [0, 1]

    /// Marginal: P(evidence) — normalizing constant
    /// Estimated from sibling node distribution
    pub marginal: f64,  // [0, 1], default: 0.5

    /// Posterior: computed by Bayes' theorem
    /// P(node | evidence) = (prior * likelihood) / marginal
    /// This is what scores, prune, and consensus use
    pub posterior: f64,  // [0, 1], auto-computed

    /// Propagated confidence: posterior adjusted by upstream DAG constraints
    /// This is lower-bounded by upstream node posteriors for depends_on chains
    pub propagated: f64,  // [0, 1], auto-computed
}

impl BayesianBelief {
    pub fn compute_posterior(&mut self) {
        if self.marginal < 1e-9 { self.marginal = 0.5; }
        self.posterior = (self.prior * self.likelihood) / self.marginal;
        self.posterior = self.posterior.clamp(0.0, 1.0);
    }

    /// Simple version: prior × likelihood (no marginal normalization)
    /// More practical when marginal is hard to estimate
    pub fn simple_posterior(&self) -> f64 {
        (self.prior * self.likelihood).clamp(0.0, 1.0)
    }
}
```

---

## Propagation Algorithm

### `propagate_confidence` — Core Function

```rust
/// Propagate confidence through the DAG using topological order.
/// Must be called after any update to node confidence or edge set.
pub fn propagate_confidence(
    store: &mut DeliberationStore,
    session_id: &str,
) -> Result<PropagationReport, ThinkError> {
    let session = store.get_session_mut(session_id)?;

    // 1. Topological sort (existing edges already form a DAG)
    let topo_order = topological_sort(&session.nodes, &session.edges)?;

    let mut updated_count = 0;

    for node_id in &topo_order {
        let node = session.get_node(node_id)?;
        let belief = &mut node.belief;

        // 2. Compute posterior from node's own evidence
        belief.compute_posterior();

        // 3. Gather upstream propagated values
        let upstream_values: Vec<f64> = session.edges.iter()
            .filter(|e| e.to == *node_id)
            .filter_map(|e| {
                let upstream = session.get_node(&e.from).ok()?;
                Some(match e.edge_type {
                    EdgeType::DependsOn => {
                        // Downstream cannot exceed upstream confidence
                        upstream.belief.propagated
                    },
                    EdgeType::Supports => {
                        // Supporting node boosts (weighted average with prior)
                        upstream.belief.propagated * 0.3
                    },
                    EdgeType::Conflicts => {
                        // Conflicting node reduces confidence
                        -upstream.belief.propagated * 0.2
                    },
                    EdgeType::ContradictsFatally => {
                        // Fatal contradiction: reduces dramatically
                        -upstream.belief.propagated * 0.5
                    },
                    _ => 0.0,
                })
            })
            .collect();

        // 4. Compute propagated confidence
        let depends_on_min: Option<f64> = session.edges.iter()
            .filter(|e| e.to == *node_id && matches!(e.edge_type, EdgeType::DependsOn))
            .filter_map(|e| session.get_node(&e.from).ok())
            .map(|n| n.belief.propagated)
            .reduce(f64::min);

        let mut propagated = belief.posterior;

        // Hard constraint: never exceed minimum upstream dependency
        if let Some(min_upstream) = depends_on_min {
            propagated = propagated.min(min_upstream);
        }

        // Soft adjustments from support/conflict edges
        let adjustment: f64 = upstream_values.iter().sum::<f64>().clamp(-0.3, 0.3);
        propagated = (propagated + adjustment).clamp(0.0, 1.0);

        if (propagated - node.belief.propagated).abs() > 1e-6 {
            updated_count += 1;
        }
        node.belief.propagated = propagated;

        // 5. Write propagated value back to legacy confidence_score for compatibility
        node.confidence_score = propagated;
    }

    Ok(PropagationReport {
        session_id: session_id.to_string(),
        nodes_updated: updated_count,
        topo_depth: topo_order.len(),
    })
}
```

---

## New Tools

### `propagate_confidence`

```json
{
  "name": "propagate_confidence",
  "description": "Run Bayesian belief propagation across the entire reasoning DAG. After propagation, each node's confidence_score reflects not just its own evidence quality but also the confidence of all nodes it depends on. A node cannot be more confident than its weakest dependency. Automatically called after add_thought_node, link_thoughts, and score_thoughts.",
  "parameters": {
    "deliberation_id": "string"
  }
}
```

### `set_node_belief`

```json
{
  "name": "set_node_belief",
  "description": "Explicitly set the Bayesian belief parameters for a node. Use when you have explicit prior probability, likelihood, or evidence strength assessments. After setting, propagation updates downstream nodes automatically.",
  "parameters": {
    "deliberation_id": "string",
    "node_id": "string",
    "prior": "number? — Initial confidence before graph context [0,1]",
    "likelihood": "number? — P(evidence | node correct) [0,1]",
    "marginal": "number? — Normalizing constant [0,1], default 0.5"
  }
}
```

### `get_confidence_flow`

```json
{
  "name": "get_confidence_flow",
  "description": "Visualize how confidence propagates from a root node to all its descendants. Shows the propagation path, value at each step, and where the largest confidence drops occur.",
  "parameters": {
    "deliberation_id": "string",
    "root_node_id": "string"
  }
}
```

---

## Practical Implications for Reasoning

### The Dependency Chain Principle
```
Node A: "Microservices improve deployability"       prior=0.85, posterior=0.82, propagated=0.82
  ↓ depends_on
Node B: "Our system needs independent deployment"   prior=0.60, posterior=0.58, propagated=0.58
  ↓ depends_on
Node C: "Therefore: adopt microservices"            prior=0.90, posterior=0.85, propagated=min(0.58, 0.85)=0.58
```

The agent thinks C is 0.90 confident, but the propagated value is 0.58 because B is uncertain. **This surfaces the actual weak link in the argument chain.**

### The Support Boost Principle
```
Node A: "Team size > 15 engineers" (confirmed fact)   propagated=0.95
  ↓ supports
Node B: "Microservices are appropriate" (claim)        prior=0.70 → propagated≈0.79 (boosted by A)
```

### The Conflict Dampening Principle
```
Node A: "Monolith performed better in case study X"   propagated=0.85
  ↓ conflicts (weight: -0.2)
Node B: "Microservices are always better"              prior=0.80 → propagated≈0.63 (reduced by A)
```

---

## Migration from Legacy `confidence_score`

All existing tools that read `confidence_score` continue to work. When:
- `BayesianBelief` is not set: `propagated = confidence_score` (legacy value unchanged)
- `BayesianBelief` IS set: `confidence_score = propagated` (overwritten with Bayesian result)

This is backward-compatible.

---

## Auto-Propagation Trigger Points

Propagation should auto-trigger (or be offered) after:
1. `link_thoughts` — new edge changes propagation paths
2. `set_node_belief` — upstream prior changed
3. `verify_thoughts` — verification result changes likelihood
4. `submit_challenge` (T3-3B) — strong challenge reduces likelihood
5. `score_thoughts` — new scores assigned

---

## Success Criteria

- [ ] `BayesianBelief` struct added to `DeliberationNode`
- [ ] Topological sort of DAG edges implemented
- [ ] `propagate_confidence` traverses topo-sorted nodes correctly
- [ ] `depends_on` chains enforce confidence ceiling (downstream ≤ upstream)
- [ ] `supports` edges apply positive adjustment
- [ ] `conflicts` edges apply negative adjustment  
- [ ] `set_node_belief` allows explicit prior/likelihood/marginal assignment
- [ ] `get_confidence_flow` traces propagation path from a root
- [ ] Legacy `confidence_score` field synchronized with `propagated`
- [ ] Propagation triggered automatically on `link_thoughts` and `score_thoughts`

---

## References

- Pearl, 1988 — "Probabilistic Reasoning in Intelligent Systems: Networks of Plausible Inference"
- Tversky & Kahneman, 1983 — "Extensional vs. Intuitive Reasoning: The Conjunction Fallacy" (Psychological Review)
- Tetlock, 2005 — "Expert Political Judgment: How Good Is It? How Can We Know?"
- Pollock, 1995 — "Cognitive Carpentry: A Blueprint for How to Build a Person"
- Wikipedia: "Bayesian network" — https://en.wikipedia.org/wiki/Bayesian_network
- Wikipedia: "Belief propagation" — https://en.wikipedia.org/wiki/Belief_propagation
