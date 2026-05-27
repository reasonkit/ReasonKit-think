# T5-5B: PageRank-Based Importance Propagation

**Tier:** 5 — Graph Topology Enhancement  
**Priority:** P3  
**Status:** TODO  
**Effort:** Low–Medium (1–2 days)  
**Depends on:** T5-5A (signed edge weights from new edge types)

---

## Problem Statement

Currently, nodes are pruned based purely on their individual `confidence_score`. But a node's **importance to the overall argument** is not the same as its individual quality score:

- A mediocre node (score: 0.55) that 8 other nodes depend on is more important than an excellent node (score: 0.90) that no other node references.
- PageRank-style propagation assigns importance based on the structure of the graph, not just individual node quality.

This is exactly the insight behind Google's PageRank: a page is important if important pages link to it. In the reasoning DAG, a node is important if important nodes depend on it.

---

## Academic Research

### PageRank (Page, Brin, Motwani, Winograd, 1999)
- "The PageRank Citation Ranking: Bringing Order to the Web" — Stanford Technical Report
- PR(A) = (1-d) + d × Σ(PR(T_i) / C(T_i))
  where d = damping factor (0.85), T_i = pages linking to A, C(T_i) = outbound links of T_i
- **Application:** Replace "pages linking to A" with "nodes that `depends_on` or `supports` node A"

### Signed PageRank / Sentiment-Aware Ranking
- Traditional PageRank: all links are positive (a link = endorsement)
- Signed networks: some edges are positive (supports) and some are negative (conflicts)
- In signed PageRank, being referenced by a `conflicts` edge should *not* increase importance
- **Application:** Use edge sign (positive/negative) to determine contribution to PageRank sum

### HITS Algorithm (Kleinberg, 1999)
- "Authoritative Sources in a Hyperlinked Environment" — JACM
- Assigns two scores: Hub (points to good authorities) and Authority (pointed to by good hubs)
- **Application:** Nodes that many other nodes depend on = Authorities; nodes that reference many = Hubs

### Graph-Based Relevance in NLP (Mihalcea & Tarau, 2004)
- TextRank — applies PageRank to text graphs for extractive summarization
- A sentence is important if it's semantically similar to other important sentences
- **Application:** validates using graph topology for reasoning node importance

---

## Core Algorithm

### Signed Importance Propagation

```rust
/// Compute importance scores for all nodes using signed PageRank.
/// Returns a map of node_id → importance_score [0, 1].
pub fn compute_pagerank(
    nodes: &[DeliberationNode],
    edges: &[ThoughtEdge],
    config: &PageRankConfig,
) -> HashMap<String, f64> {
    let n = nodes.len();
    if n == 0 { return HashMap::new(); }

    // Initialize uniform scores
    let mut scores: HashMap<String, f64> = nodes.iter()
        .map(|node| (node.node_id.clone(), 1.0 / n as f64))
        .collect();

    // Precompute outbound edge weights per node (for normalization)
    let mut outbound_weight: HashMap<String, f64> = HashMap::new();
    for edge in edges {
        // Only positive edges contribute to outbound mass
        if edge_sign(edge) > 0.0 {
            *outbound_weight.entry(edge.from.clone()).or_insert(0.0) += edge.weight;
        }
    }

    // Power iteration
    for _iter in 0..config.max_iterations {
        let old_scores = scores.clone();
        let mut max_delta: f64 = 0.0;

        for node in nodes {
            let incoming_mass: f64 = edges.iter()
                .filter(|e| e.to == node.node_id)
                .map(|e| {
                    let sign = edge_sign(e);
                    let from_score = old_scores.get(&e.from).copied().unwrap_or(0.0);
                    let from_outbound = outbound_weight.get(&e.from).copied().unwrap_or(1.0);

                    if from_outbound < 1e-9 { return 0.0; }

                    // Signed contribution: negative edges detract
                    sign * from_score * (e.weight / from_outbound)
                })
                .sum();

            let new_score = (1.0 - config.damping) / n as f64
                + config.damping * incoming_mass.max(0.0);

            let delta = (new_score - old_scores[&node.node_id]).abs();
            max_delta = max_delta.max(delta);
            scores.insert(node.node_id.clone(), new_score.clamp(0.0, 1.0));
        }

        // Convergence check
        if max_delta < config.convergence_threshold {
            break;
        }
    }

    // Normalize to [0, 1]
    let max_score = scores.values().cloned().fold(0.0_f64, f64::max);
    if max_score > 1e-9 {
        for score in scores.values_mut() {
            *score /= max_score;
        }
    }

    scores
}

fn edge_sign(edge: &ThoughtEdge) -> f64 {
    match edge.edge_type {
        EdgeType::Supports | EdgeType::DependsOn | EdgeType::Contextualizes 
        | EdgeType::Exemplifies | EdgeType::RequiresGrounding => 1.0,
        EdgeType::Conflicts => -0.5,
        EdgeType::ContradictsFatally => -1.0,
        EdgeType::Subsumes => 0.3,     // Partially positive (acknowledges relation)
        EdgeType::AnalogousTo => 0.5,
        EdgeType::TemporallyPrecedes => 0.2,  // Weak positive (sequential)
    }
}
```

### `PageRankConfig`

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageRankConfig {
    /// Teleportation probability (standard PageRank default: 0.85)
    pub damping: f64,                // default: 0.85

    /// Maximum iterations before stopping
    pub max_iterations: usize,       // default: 50

    /// Stop when max score change per iteration < this value
    pub convergence_threshold: f64,  // default: 0.001

    /// How to blend importance score with quality score for pruning/ranking
    pub importance_weight: f64,      // default: 0.4 (40% importance, 60% quality)
    pub quality_weight: f64,         // default: 0.6
}
```

---

## Combined Score

```rust
fn compute_composite_score(
    node: &DeliberationNode,
    importance: f64,
    config: &PageRankConfig,
) -> f64 {
    let quality = node.confidence_score;  // From T4-4A propagated value
    config.quality_weight * quality + config.importance_weight * importance
}
```

This replaces the current pruning logic that uses only quality.

---

## New Tools

### `propagate_importance`

```json
{
  "name": "propagate_importance",
  "description": "Run PageRank-based importance propagation over the reasoning DAG. Each node receives an importance_score based on how many other nodes depend on or support it (weighted by those nodes' own importance). Negative edges (conflicts, contradicts_fatally) reduce the importance of the conflicting node. After running, pruning and scoring use a blend of quality and importance.",
  "parameters": {
    "deliberation_id": "string",
    "damping": "number? — Teleportation probability [0,1] (default: 0.85)",
    "importance_weight": "number? — Weight of importance vs quality in composite score (default: 0.4)"
  }
}
```

### `get_importance_ranking`

```json
{
  "name": "get_importance_ranking",
  "description": "Return nodes ranked by their composite score (blend of quality and structural importance). Shows which nodes are the most critical load-bearing elements of the reasoning structure.",
  "parameters": {
    "deliberation_id": "string",
    "top_n": "number? — Return only the top N nodes (default: 10)",
    "show_breakdown": "boolean? — Show quality vs importance score breakdown (default: true)"
  }
}
```

---

## Sample Output: `get_importance_ranking`

```json
{
  "session_id": "deliberation-abc",
  "ranking": [
    {
      "node_id": "node-7",
      "content": "The system must process 10,000 requests/second at P99 < 50ms",
      "quality_score": 0.88,
      "importance_score": 0.97,
      "composite_score": 0.916,
      "incoming_edges": 11,
      "note": "Foundation node — 11 other nodes depend on this"
    },
    {
      "node_id": "node-12",
      "content": "Rust is 20x faster than Python for CPU-bound tasks",
      "quality_score": 0.91,
      "importance_score": 0.84,
      "composite_score": 0.882,
      "incoming_edges": 7
    }
  ]
}
```

---

## HITS Extension (Optional)

If HITS is implemented, add both hub and authority scores:

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HitsScores {
    /// Authority: node is referenced by important hubs
    pub authority: f64,
    /// Hub: node references important authorities
    pub hub: f64,
}
```

- **Authority nodes** = core facts and premises (should be preserved in pruning)
- **Hub nodes** = synthesis and conclusion nodes (aggregate multiple authorities)

---

## Pruning Integration

Update `prune_thoughts` to use composite score when importance scores are available:

```rust
fn should_prune(
    node: &DeliberationNode,
    importance_scores: Option<&HashMap<String, f64>>,
    policy: &VerificationPolicy,
    config: &PageRankConfig,
) -> bool {
    let quality = node.confidence_score;

    let score = if let Some(importance_map) = importance_scores {
        let importance = importance_map.get(&node.node_id).copied().unwrap_or(0.0);
        compute_composite_score(node, importance, config)
    } else {
        quality
    };

    score < policy.prune_threshold
}
```

---

## Success Criteria

- [ ] `compute_pagerank` implements power-iteration with signed edges
- [ ] `edge_sign` assigns correct signs to all 10 edge types (T5-5A)
- [ ] `propagate_importance` tool exposes PageRank to agents
- [ ] `get_importance_ranking` returns composite-scored nodes
- [ ] `prune_thoughts` uses composite score when importance available
- [ ] `PageRankConfig` configurable via tool parameters
- [ ] Convergence verified on test DAG of 20+ nodes
- [ ] `export_reasoning_audit` includes importance scores

---

## References

- Page, Brin, Motwani, Winograd, 1999 — "The PageRank Citation Ranking: Bringing Order to the Web" (Stanford Tech Report)
- Kleinberg, 1999 — "Authoritative Sources in a Hyperlinked Environment" (JACM 46(5), 604-632)
- Mihalcea & Tarau, 2004 — "TextRank: Bringing Order into Texts" (EMNLP 2004)
- Bonacich, 1987 — "Power and Centrality: A Family of Measures" (American Journal of Sociology, 92(5), 1170-1182)
