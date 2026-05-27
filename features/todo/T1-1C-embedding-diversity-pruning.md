# T1-1C: Embedding-Based Diversity Pruning

**Tier:** 1 — Foundational Core  
**Priority:** P0  
**Status:** TODO  
**Effort:** Medium (2–3 days)  
**Depends on:** T1-1B (ScoringRubric), optionally T1-1A (embedding endpoint)

---

## Problem Statement

Current `prune_thoughts` keeps the "diversity floor" using only branch tag labels:

```rust
// Current: diversity = different branch_id strings only
let unique_branches: HashSet<&str> = kept.iter().map(|n| n.branch_id.as_str()).collect();
```

This means:
- Two nodes with completely different tags but nearly identical *content* are both kept (wasted frontier slots)
- Two nodes with the same tag but semantically different content are treated as duplicates
- Branch tag diversity is a structural artifact, not a semantic one
- The self-consistency literature shows that meaningful diversity requires *semantic* distance, not label distance

---

## Academic Research

### Self-Consistency (Wang et al., 2022)
- arXiv:2203.11171 — diverse reasoning paths require semantic diversity, not surface diversity
- Sampling 40 diverse paths then majority-voting outperforms single best-path greedy decoding by ~10pp on complex tasks

### Tree of Thoughts (Yao et al., 2023)
- arXiv:2305.10601 — beam search over thoughts requires meaningful quality + diversity signals
- Pure BFS/DFS without quality+diversity pruning degrades to random walk

### Minimum Marginal Relevance (MMR) — Classic IR
- Balances relevance (score) vs novelty (distance from already-selected items)
- `MMR(d) = λ × Score(d) - (1-λ) × max_sim(d, selected)`
- λ = 0.7 balances quality vs diversity well in practice

---

## Core Algorithm: Agglomerative Clustering + MMR Pruning

### Phase 1: Compute Pairwise Similarity

For each pair of frontier nodes, compute a similarity score:

**Heuristic path (no embedding endpoint):**
```rust
fn jaccard_similarity(a: &str, b: &str) -> f64 {
    let words_a: HashSet<&str> = a.split_whitespace().collect();
    let words_b: HashSet<&str> = b.split_whitespace().collect();
    let intersection = words_a.intersection(&words_b).count();
    let union = words_a.union(&words_b).count();
    intersection as f64 / union.max(1) as f64
}
```

**Embedding path (with embedding endpoint via ModelBackedProvider):**
- Send node contents to embedding model endpoint
- Compute cosine similarity on returned embedding vectors
- Cache embeddings keyed by `hash(content)` to avoid re-computation

### Phase 2: Agglomerative Clustering

```rust
fn cluster_nodes(nodes: &[&DeliberationNode], threshold: f64) -> Vec<Vec<usize>> {
    // Single-linkage agglomerative clustering
    // threshold: similarity above which two nodes are "same cluster"
    let mut clusters: Vec<Vec<usize>> = (0..nodes.len()).map(|i| vec![i]).collect();

    loop {
        let mut max_sim = 0.0;
        let mut merge = None;

        for i in 0..clusters.len() {
            for j in (i + 1)..clusters.len() {
                // Min similarity between any pair across clusters (single-linkage)
                for &ni in &clusters[i] {
                    for &nj in &clusters[j] {
                        let sim = similarity(&nodes[ni].content, &nodes[nj].content);
                        if sim > max_sim {
                            max_sim = sim;
                            merge = Some((i, j));
                        }
                    }
                }
            }
        }

        if max_sim < threshold || merge.is_none() {
            break;
        }

        let (i, j) = merge.unwrap();
        let cluster_j = clusters.remove(j);
        clusters[i].extend(cluster_j);
    }

    clusters
}
```

### Phase 3: MMR Selection

From each cluster, select the highest-scoring representative. Then apply MMR to select the final frontier set:

```rust
fn mmr_select(
    candidates: &[&DeliberationNode],
    scores: &HashMap<String, f64>,
    target_size: usize,
    lambda: f64,  // 0.0 = max diversity, 1.0 = max relevance
) -> Vec<String> {
    let mut selected: Vec<&DeliberationNode> = Vec::new();
    let mut remaining: Vec<&DeliberationNode> = candidates.to_vec();

    while selected.len() < target_size && !remaining.is_empty() {
        let best_idx = remaining.iter().enumerate().max_by(|(_, a), (_, b)| {
            let score_a = mmr_score(a, &selected, scores, lambda);
            let score_b = mmr_score(b, &selected, scores, lambda);
            score_a.partial_cmp(&score_b).unwrap()
        }).map(|(i, _)| i).unwrap();

        selected.push(remaining.remove(best_idx));
    }

    selected.iter().map(|n| n.node_id.clone()).collect()
}

fn mmr_score(
    node: &DeliberationNode,
    selected: &[&DeliberationNode],
    scores: &HashMap<String, f64>,
    lambda: f64,
) -> f64 {
    let relevance = scores.get(&node.node_id).copied().unwrap_or(0.5);
    let max_similarity = selected.iter()
        .map(|s| similarity(&node.content, &s.content))
        .fold(0.0_f64, f64::max);

    lambda * relevance - (1.0 - lambda) * max_similarity
}
```

---

## Technical Specification

### Updated `VerificationPolicy`

Add diversity configuration to the existing `VerificationPolicy` struct:

```rust
// Add to existing VerificationPolicy struct (src/main.rs ~line 450)
pub struct VerificationPolicy {
    // ... existing fields ...

    /// Similarity threshold above which nodes are considered duplicates [0.0, 1.0]
    /// Default: 0.75 (nodes sharing >75% word overlap are near-duplicates)
    pub similarity_threshold: f64,

    /// MMR lambda: balance between relevance (1.0) and diversity (0.0)
    /// Default: 0.7 (favor relevance slightly)
    pub diversity_lambda: f64,

    /// Minimum number of distinct semantic clusters to maintain
    pub min_diversity_clusters: usize,

    /// Embedding cache: content_hash → Vec<f32>
    #[serde(skip)]
    pub embedding_cache: HashMap<u64, Vec<f32>>,
}
```

### Embedding Cache

```rust
use std::hash::{Hash, Hasher};
use std::collections::hash_map::DefaultHasher;

fn content_hash(content: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    hasher.finish()
}

// Cache embeddings: content_hash → Vec<f32>
// Stored in-session, not persisted (embeddings are model-dependent)
pub struct EmbeddingCache {
    inner: HashMap<u64, Vec<f32>>,
    hits: u64,
    misses: u64,
}
```

---

## Updated `prune_thoughts` Tool Behavior

### Current behavior:
1. Sort by score
2. Keep top-N by score
3. Ensure at least 1 node per branch tag (diversity floor)

### New behavior:
1. Compute pairwise similarity matrix for all frontier nodes
2. Cluster nodes with agglomerative clustering (threshold from `VerificationPolicy.similarity_threshold`)
3. From each cluster, keep highest-scored representative
4. Apply MMR selection across cluster representatives to reach `beam_width`
5. Guarantee: at least `min_diversity_clusters` distinct semantic clusters in output
6. Emit pruning stats: how many near-duplicate clusters collapsed, diversity score of final frontier

### Output Enrichment

```json
{
  "pruned": ["node_b2", "node_c3"],
  "kept": ["node_a1", "node_b1", "node_c1", "node_d1"],
  "diversity_stats": {
    "clusters_found": 6,
    "clusters_after_pruning": 4,
    "near_duplicates_removed": 2,
    "similarity_threshold_used": 0.75,
    "frontier_semantic_diversity_score": 0.82
  }
}
```

---

## Tool: `compute_frontier_diversity`

New diagnostic tool to inspect the semantic diversity of the current frontier before pruning:

```json
{
  "name": "compute_frontier_diversity",
  "description": "Analyze the semantic diversity of current frontier nodes. Returns similarity matrix, cluster groupings, and a diversity score. Use before prune_thoughts to understand what pruning will do.",
  "parameters": {
    "deliberation_id": "string",
    "similarity_method": "string? — 'jaccard' | 'embedding' (default: 'jaccard')"
  }
}
```

---

## Implementation Steps

1. Add `similarity_threshold`, `diversity_lambda`, `min_diversity_clusters` to `VerificationPolicy`
2. Implement `jaccard_similarity` function
3. Implement `cluster_nodes` (agglomerative, single-linkage)
4. Implement `mmr_select`
5. Replace `prune_thoughts` body with new cluster→MMR pipeline
6. Add `compute_frontier_diversity` diagnostic tool
7. Add `EmbeddingCache` struct (in-session, not persisted)
8. Wire embedding path to `ModelBackedProvider` when active
9. Add diversity stats to `prune_thoughts` response

---

## Example: Before vs After

**Before (current):** 8 frontier nodes, 4 are near-duplicates of each other with slightly different wording.
→ All 4 kept because they have different `branch_id` tags.
→ 4 slots wasted on semantically redundant content.

**After:** Same 8 nodes.
→ Similarity matrix computed: nodes 2, 4, 6, 7 cluster together (Jaccard > 0.75).
→ Node 6 has highest score in cluster → kept; 2, 4, 7 pruned.
→ 4 slots freed for genuinely diverse branches.
→ Beam search explores more of the reasoning space.

---

## Success Criteria

- [ ] `prune_thoughts` returns `diversity_stats` in response
- [ ] Near-duplicate nodes are collapsed to best representative
- [ ] `compute_frontier_diversity` tool functional
- [ ] Jaccard-based clustering works without any external dependencies
- [ ] Embedding-based path activates when `ModelBackedProvider` available
- [ ] `similarity_threshold` and `diversity_lambda` configurable via `set_verification_policy`

---

## References

- MMR: Carbonell & Goldstein, 1998 — "The Use of MMR, Diversity-Based Reranking for Reordering Documents"
- Self-Consistency: arXiv:2203.11171
- Tree of Thoughts: arXiv:2305.10601
- Agglomerative clustering: standard CS algorithm, Wikipedia + scipy docs
