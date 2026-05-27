# T2-2A: AoT — Algorithm of Thoughts

**Tier:** 2 — New Reasoning Paradigms  
**Priority:** P3  
**Status:** TODO  
**Effort:** Medium (2–3 days)  
**Depends on:** T1-1B (ScoringRubric), T1-1A (add_thought_node)

---

## Problem Statement

ReasonKit's `expand_thoughts` generates branches using four strategies (Diverse, LeastToMost, Contrarian, Direct), each with five hard-coded template strings. These templates produce structurally similar nodes regardless of the problem domain. There is no enforcement of *algorithmic* reasoning patterns — the kind of step-by-step logic structures that humans use when solving well-defined classes of problems (search, induction, proof, optimization).

**Algorithm of Thoughts (AoT)** addresses this by constraining exploration to known algorithmic templates, forcing the reasoning DAG to follow rigorous computational thinking patterns.

---

## Academic Research

### Algorithm of Thoughts (Sel et al., 2023)
- **Paper:** "Algorithm of Thoughts: Enhancing Exploration of Ideas in Large Language Models" (arXiv:2308.10379)
- **Key insight:** In-context learning with algorithmic examples outperforms both standard CoT and ToT by guiding models through structured search algorithms. The model internalizes the algorithmic pattern and applies it more efficiently.
- **Core contribution:** Use algorithms (DFS, BFS, dynamic programming) as few-shot examples to guide LLM reasoning paths.

### Algorithmic Reasoning (Scratchpad — Nye et al., 2021)
- **Paper:** "Show Your Work: Scratchpad for Intermediate Computation" (arXiv:2112.00114)
- **Key insight:** Models that emit intermediate computation steps outperform those that jump directly to answers, especially for multi-step logic.

### MeansEnds Analysis (Classic AI — Newell & Simon, 1972)
- GPS (General Problem Solver) formalized means-ends analysis: identify difference between current state and goal, select operator that reduces difference, apply recursively.
- Maps naturally to the GoT DAG structure.

### Proof by Contradiction (Mathematical Reasoning)
- Foundational logical technique: assume negation of conclusion, derive contradiction, conclude original statement.
- Valuable for validation steps in reasoning pipelines.

---

## Algorithm Templates

Define 6 core algorithm templates as Rust enums:

```rust
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub enum AlgorithmTemplate {
    /// Reduce problem to two halves; apply predicate to identify which half contains solution
    BinarySearch {
        predicate: String,           // "Is the solution in the first half?"
        lower_bound: String,         // Description of lower bound
        upper_bound: String,         // Description of upper bound
        midpoint_probe: String,      // What to check at midpoint
    },

    /// Break problem into independent subproblems; solve each; merge solutions
    DivideAndConquer {
        subproblems: Vec<String>,        // List of independent sub-questions
        merge_strategy: String,          // How to combine sub-answers
        base_case: String,               // Simplest solvable case
    },

    /// Assume opposite of goal is true; derive contradiction to prove goal
    ProofByContradiction {
        hypothesis: String,              // The claim to prove
        negated_hypothesis: String,      // Assume this is true
        contradiction_target: String,    // What contradiction we expect to find
    },

    /// Prove base case; prove inductive step; conclude for all cases
    Induction {
        base_case: String,               // Simplest case proof
        inductive_hypothesis: String,    // Assume true for n
        inductive_step: String,          // Prove true for n+1
        conclusion: String,              // What the induction proves
    },

    /// Identify gap between current state and goal; select action to reduce gap; repeat
    MeansEndsAnalysis {
        current_state: String,
        goal_state: String,
        operators: Vec<String>,          // Available problem-solving actions
        sub_goals: Vec<String>,          // Intermediate goals to reduce gap
    },

    /// Define subproblem; memoize solutions; build up from base cases
    DynamicProgramming {
        state_definition: String,        // What the DP state represents
        recurrence_relation: String,     // How to compute from subproblems
        base_cases: Vec<String>,         // Starting points
        memoization_key: String,         // What to cache
    },
}
```

---

## New Tool: `apply_algorithm_template`

```json
{
  "name": "apply_algorithm_template",
  "description": "Scaffold a reasoning sub-tree using a formal algorithmic template. The template constrains the DAG structure to follow rigorous computational thinking (binary search, divide-and-conquer, proof by contradiction, induction, means-ends analysis, dynamic programming). Use when the problem has a known structural type that matches an algorithm.",
  "parameters": {
    "deliberation_id": "string",
    "root_node_id": "string — The node this algorithm sub-tree hangs from",
    "template": "object — AlgorithmTemplate (see schema)",
    "auto_expand": "boolean? — If true, automatically create all template nodes (default: true)"
  }
}
```

### What It Creates in the DAG

**BinarySearch example:**
```
root_node [Binary Search: "Find the root cause of X"]
├── node_lower [Lower bound: "If X is caused by A, then..."]
│   └── node_lower_probe [Probe at midpoint: "Check condition C"]
└── node_upper [Upper bound: "If X is caused by B, then..."]
    └── node_upper_probe [Probe at midpoint: "Check condition D"]
```

All created nodes have:
- `tags: ["algorithm_template", "binary_search"]` (or relevant template name)
- `provenance.algorithm_template = "BinarySearch"`
- `depends_on` edges enforcing the template's execution order
- `branch_label` = template step name (e.g., "Lower Bound", "Inductive Step")

---

## Template Node Generation

```rust
impl AlgorithmTemplate {
    pub fn generate_nodes(&self, root_id: &str, session_id: &str) -> Vec<TemplateNode> {
        match self {
            Self::BinarySearch { predicate, lower_bound, upper_bound, midpoint_probe } => {
                vec![
                    TemplateNode {
                        content: format!("Binary Search Setup: {}\nPredicate: {}", root_id, predicate),
                        parent_ids: vec![root_id.to_string()],
                        tags: vec!["binary_search".into(), "setup".into()],
                        branch_label: "Problem Bisection".into(),
                        depends_on: vec![root_id.to_string()],
                    },
                    TemplateNode {
                        content: format!("Lower Half: {}", lower_bound),
                        parent_ids: vec![root_id.to_string()],
                        tags: vec!["binary_search".into(), "lower_bound".into()],
                        branch_label: "Lower Bound Branch".into(),
                        depends_on: vec![],
                    },
                    TemplateNode {
                        content: format!("Upper Half: {}", upper_bound),
                        parent_ids: vec![root_id.to_string()],
                        tags: vec!["binary_search".into(), "upper_bound".into()],
                        branch_label: "Upper Bound Branch".into(),
                        depends_on: vec![],
                    },
                    TemplateNode {
                        content: format!("Midpoint Probe: {}", midpoint_probe),
                        parent_ids: vec!["lower_bound_node".into(), "upper_bound_node".into()],
                        tags: vec!["binary_search".into(), "probe".into()],
                        branch_label: "Convergence Check".into(),
                        depends_on: vec!["lower_bound_node".into(), "upper_bound_node".into()],
                    },
                ]
            },
            // ... other templates ...
        }
    }
}
```

---

## New Prompt: `algorithm-of-thoughts-pack`

A new MCP prompt to help the agent select and configure algorithm templates:

```
ALGORITHM OF THOUGHTS REASONING GUIDE

You are applying structured algorithmic reasoning to a complex problem.
Select the most appropriate algorithm template based on the problem type:

BinarySearch → Problem with a monotone predicate; find threshold/boundary
DivideAndConquer → Problem decomposes into independent sub-problems of same type  
ProofByContradiction → Need to prove a claim; assume its negation leads to impossibility
Induction → Pattern holds for base case; prove it holds for general case
MeansEndsAnalysis → Gap between current state and goal; identify bridging actions
DynamicProgramming → Overlapping subproblems; optimal substructure exists

Current problem: {problem_statement}

Step 1: Identify which algorithm class best fits this problem and why.
Step 2: Define the template parameters precisely.
Step 3: Call apply_algorithm_template with your selected template.
```

---

## Integration with Existing Code

| Location | Change |
|----------|--------|
| `ExpandStrategy` enum | Add `AlgorithmOfThoughts { template: AlgorithmTemplate }` variant |
| `expand_thoughts` handler | When strategy = AoT, delegate to `apply_algorithm_template` |
| `DeliberationNode.provenance` | Add `algorithm_template: Option<String>` field |
| Prompts section | Add `algorithm-of-thoughts-pack` prompt |

---

## Example Interaction

**Problem:** "Why is our database query slow?"

```
Agent: apply_algorithm_template({
  deliberation_id: "session_1",
  root_node_id: "problem_root",
  template: {
    type: "BinarySearch",
    predicate: "Is the slowness in the query planning phase?",
    lower_bound: "Query planning is fast; execution is slow",
    upper_bound: "Query planning is slow; bad execution plan generated",
    midpoint_probe: "Check EXPLAIN output: is estimated vs actual row count off by >10x?"
  }
})

→ Creates 4 structured nodes forcing systematic bisection of the problem space
→ Agent follows template: checks planning, checks execution, converges on root cause
```

---

## Success Criteria

- [ ] All 6 templates defined and produce correct DAG sub-trees
- [ ] `apply_algorithm_template` tool registered and functional
- [ ] Template nodes have correct `depends_on` edges (no cycle violations)
- [ ] `algorithm-of-thoughts-pack` prompt accessible
- [ ] `ExpandStrategy::AlgorithmOfThoughts` variant added
- [ ] `provenance.algorithm_template` field populated on generated nodes

---

## References

- AoT: arXiv:2308.10379 — "Algorithm of Thoughts: Enhancing Exploration of Ideas in LLMs"
- Scratchpad: arXiv:2112.00114 — "Show Your Work: Scratchpads for Intermediate Computation"
- GPS (Means-Ends Analysis): Newell & Simon, 1972 — "Human Problem Solving"
- Tree of Thoughts: arXiv:2305.10601
