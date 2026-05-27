# T2-2C: MCTS — Monte Carlo Tree Search for Deliberation

**Tier:** 2 — New Reasoning Paradigms  
**Priority:** P2  
**Status:** TODO  
**Effort:** High (3–4 days)  
**Depends on:** T1-1B (ScoringRubric), T1-1A (ModelBackedProvider for rollout evaluation)

---

## Problem Statement

ReasonKit's current deliberation uses **greedy beam search**: expand top-scored nodes, keep top-K, discard the rest. This has a fundamental flaw: it can get stuck in local optima. A path that looks mediocre after one expansion step might lead to the best final answer after three steps. Greedy beam search never discovers this because it prunes that path early.

**Monte Carlo Tree Search (MCTS)** solves this with a **principled exploration-exploitation balance**: each tree node has a visit count and cumulative reward, and selection follows UCB1 (Upper Confidence Bound), which guarantees convergence to optimal paths given enough budget.

---

## Academic Research

### RAP — Reasoning via Planning (Hao et al., 2023)
- **Paper:** "Reasoning with Language Model is Planning with World Model" (arXiv:2305.14992)
- **Key insight:** Formulate LLM reasoning as MCTS over a "world model" where each thought = a state transition. Outperforms ToT on multi-step planning tasks (Blocksworld, GSM8K, ProntoQA).
- **RAP-specific:** Uses the LLM itself as both the world model (state transition) and reward model (value estimation).

### AlphaGo / AlphaZero (Silver et al., 2016/2018)
- MCTS + neural network value function is the gold standard for complex combinatorial search
- UCB1 selection balances exploration (low visit count) vs exploitation (high reward)
- **Application:** Our reasoning DAG is the tree; each node evaluation = rollout; LLM scoring = value function

### TS-LLM (Feng et al., 2023)
- **Paper:** "Alphazero-Like Tree-Search Can Guide Large Language Model Decoding and Training" (arXiv:2309.17179)
- Shows MCTS outperforms beam search for complex logical reasoning by finding globally better paths

### UCB1 Formula (Auer et al., 2002)
```
UCB1(n) = Q(n)/N(n) + C × √(ln(N_parent) / N(n))
```
Where:
- `Q(n)` = cumulative reward from all rollouts through node n
- `N(n)` = visit count of node n  
- `C` = exploration constant (typically √2 ≈ 1.414)
- `N_parent` = visit count of parent node

High `Q/N` = high exploitation (good node found via experience)
High `√(ln(N_parent)/N(n))` = high exploration (infrequently visited)

---

## MCTS Architecture for ReasonKit

### State Representation
Each `DeliberationNode` is an MCTS state. The DAG edge structure is the tree.

### Four MCTS Phases

**Selection:** Traverse the DAG from root following UCB1 until reaching a leaf node.

**Expansion:** From the leaf node, call `expand_thoughts` to create one new child node.

**Simulation (Rollout):** From the new child, evaluate its quality:
- **Fast rollout:** Use heuristic scoring (no LLM) — quick but approximate
- **Deep rollout:** Run 2–3 more expansion steps and score the resulting subtree — more accurate

**Backpropagation:** Update `visit_count` and `rollout_reward` for all nodes on the path from the newly expanded node back to root.

---

## Technical Specification

### Extended `DeliberationNode`

```rust
// Add to DeliberationNode struct (src/main.rs ~line 800)
pub struct DeliberationNode {
    // ... existing fields ...

    /// MCTS statistics (populated when using mcts_select tool)
    pub mcts_visit_count: u32,
    pub mcts_cumulative_reward: f64,
    pub mcts_ucb1_score: f64,     // Cached for display; recomputed each iteration

    /// Whether this node has been fully explored (all children expanded)
    pub mcts_terminal: bool,
}
```

### MCTS Session Configuration

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MctsConfig {
    /// Total MCTS iterations (= number of times Selection→Expansion→Simulation→Backprop runs)
    pub budget: u32,               // default: 50

    /// UCB1 exploration constant C
    pub exploration_constant: f64, // default: 1.414 (√2)

    /// Rollout depth (how many steps to look ahead in simulation phase)
    pub rollout_depth: usize,      // default: 2

    /// Rollout type
    pub rollout_type: RolloutType,

    /// Maximum children per node (expansion branching factor)
    pub max_children: usize,       // default: 4

    /// Minimum visits before backpropagation trust (low visits = high variance)
    pub min_visits_trust: u32,     // default: 3
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RolloutType {
    /// Fast: score the newly expanded node directly (single evaluation)
    Shallow,
    /// Deep: expand 2-3 more steps from new node, average scores
    Deep { depth: usize },
    /// LLM-backed value estimate (requires ModelBackedProvider)
    LlmValued,
}
```

---

## New Tool: `mcts_select`

```json
{
  "name": "mcts_select",
  "description": "Run Monte Carlo Tree Search iterations over the reasoning deliberation graph. MCTS uses UCB1 selection to balance exploring new reasoning paths vs deepening known good paths. Produces a recommended path through the reasoning graph after exhausting the iteration budget.",
  "parameters": {
    "deliberation_id": "string",
    "budget": "integer? — Number of MCTS iterations (default: 50)",
    "exploration_constant": "number? — UCB1 C parameter (default: 1.414; higher=more exploration)",
    "rollout_type": "string? — 'shallow' | 'deep' | 'llm_valued' (default: 'shallow')",
    "rollout_depth": "integer? — Depth for deep rollouts (default: 2)"
  }
}
```

### Return Value

```json
{
  "iterations_run": 50,
  "recommended_path": ["node_root", "node_a2", "node_a2_c1", "node_a2_c1_d3"],
  "recommended_path_composite_score": 0.847,
  "top_nodes_by_ucb1": [
    {"node_id": "node_a2", "ucb1": 1.23, "visits": 12, "avg_reward": 0.81},
    {"node_id": "node_b1", "ucb1": 1.18, "visits": 8, "avg_reward": 0.76}
  ],
  "exploration_coverage": 0.73,  // % of tree nodes visited at least once
  "convergence_detected": true   // UCB1 scores stabilized after iteration 38
}
```

---

## MCTS Implementation (Pseudo-Rust)

```rust
async fn run_mcts(
    session: &mut DeliberationSession,
    config: &MctsConfig,
    provider: Option<&dyn AnalysisProvider>,
) -> MctsResult {
    for iteration in 0..config.budget {
        // 1. SELECTION: traverse tree by UCB1 from root
        let (selected_node_id, path) = select_by_ucb1(session, config.exploration_constant);

        // 2. EXPANSION: expand selected node if not terminal
        let new_node_id = if !session.get_node(&selected_node_id).mcts_terminal {
            expand_one_node(session, &selected_node_id).await
        } else {
            selected_node_id.clone()  // Already terminal; evaluate as-is
        };

        // 3. SIMULATION: rollout from new node
        let reward = match &config.rollout_type {
            RolloutType::Shallow => {
                quick_evaluate_node(session.get_node(&new_node_id), &session.scoring_rubric)
            },
            RolloutType::Deep { depth } => {
                deep_rollout(session, &new_node_id, *depth).await
            },
            RolloutType::LlmValued => {
                provider.unwrap().evaluate_node(session.get_node(&new_node_id), session).await
                    .composite
            },
        };

        // 4. BACKPROPAGATION: update statistics on path back to root
        for node_id in &path {
            let node = session.get_node_mut(node_id);
            node.mcts_visit_count += 1;
            node.mcts_cumulative_reward += reward;
        }

        // Update UCB1 scores for all nodes
        update_ucb1_scores(session, config.exploration_constant);

        // Check convergence: if top UCB1 unchanged for N iterations, stop early
        if convergence_detected(session, iteration) {
            break;
        }
    }

    extract_recommended_path(session)
}

fn select_by_ucb1(session: &DeliberationSession, c: f64) -> (String, Vec<String>) {
    let mut path = vec![];
    let mut current = session.root_node_id.clone();

    loop {
        path.push(current.clone());
        let children = session.get_children(&current);

        if children.is_empty() {
            return (current, path);  // Leaf node
        }

        // Select child with highest UCB1
        let parent_visits = session.get_node(&current).mcts_visit_count as f64;
        let best_child = children.iter().max_by(|a, b| {
            ucb1(a, parent_visits, c).partial_cmp(&ucb1(b, parent_visits, c)).unwrap()
        }).unwrap();

        current = best_child.node_id.clone();
    }
}

fn ucb1(node: &DeliberationNode, parent_visits: f64, c: f64) -> f64 {
    if node.mcts_visit_count == 0 {
        return f64::INFINITY;  // Unvisited nodes are always selected first
    }
    let exploitation = node.mcts_cumulative_reward / node.mcts_visit_count as f64;
    let exploration = c * (parent_visits.ln() / node.mcts_visit_count as f64).sqrt();
    exploitation + exploration
}
```

---

## Comparison: Beam Search vs MCTS

| Aspect | Current Beam Search | MCTS |
|--------|--------------------|----|
| Selection | Greedy (top-K by score) | UCB1 (principled exploration-exploitation) |
| Local optima | Vulnerable | Resistant (exploration ensures alternatives visited) |
| Budget use | Fixed branching factor | Adaptive (more budget to promising paths) |
| Theoretical guarantees | None | Converges to optimal with sufficient budget |
| Compute cost | O(breadth × depth) | O(budget) — tunable |
| Best for | Known-good heuristic scoring | When scoring uncertainty is high |

---

## Integration

| Location | Change |
|----------|--------|
| `DeliberationNode` struct | Add `mcts_visit_count`, `mcts_cumulative_reward`, `mcts_ucb1_score`, `mcts_terminal` |
| `DeliberationSession` | Add `mcts_config: Option<MctsConfig>` |
| New tool | Register `mcts_select` |
| `reasoning_autopilot` | Add option to use MCTS instead of beam search |

---

## Success Criteria

- [ ] `mcts_select` runs N iterations and returns recommended path
- [ ] UCB1 formula correctly implemented and verified with unit tests
- [ ] Backpropagation correctly updates all ancestors
- [ ] Convergence detection stops early when stable
- [ ] `mcts_visit_count` and `mcts_cumulative_reward` visible in `export_reasoning_audit`
- [ ] Works in shallow (heuristic) mode without ModelBackedProvider

---

## References

- RAP: arXiv:2305.14992 — "Reasoning with Language Model is Planning with World Model"
- TS-LLM: arXiv:2309.17179 — "AlphaZero-like Tree-Search Can Guide LLM Decoding"
- UCB1: Auer et al., 2002 — "Finite-time Analysis of the Multiarmed Bandit Problem"
- AlphaGo: Silver et al., 2016 — Nature
- Tree of Thoughts: arXiv:2305.10601
