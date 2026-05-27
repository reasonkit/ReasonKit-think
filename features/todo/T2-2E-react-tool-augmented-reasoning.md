# T2-2E: ReAct / ReWOO — Tool-Augmented Reasoning Nodes

**Tier:** 2 — New Reasoning Paradigms  
**Priority:** P1  
**Status:** TODO  
**Effort:** Medium–High (3 days)  
**Depends on:** T1-1A (add_thought_node), T1-1B (ScoringRubric)

---

## Problem Statement

The `verify_thoughts` tool currently evaluates **caller-supplied evidence only** — it does not perform any independent verification. The agent must gather evidence externally and then pass it in. There is no formal structure in the reasoning DAG for:
- Recording *what tool was called* as part of the reasoning
- Recording *what the tool returned* as an observation
- Making the interleaving of reasoning and external tool use visible and auditable

Without this, the reasoning graph and the real-world grounding operations are invisible to each other. **ReAct / ReWOO** addresses this by making tool calls first-class citizens in the reasoning graph.

---

## Academic Research

### ReAct (Yao et al., 2022)
- **Paper:** "ReAct: Synergizing Reasoning and Acting in Language Models" (arXiv:2210.03629, in SOURCES.md)
- **Key insight:** Interleave *Thought* steps (reasoning) with *Action* steps (tool calls) and *Observation* steps (tool results). This grounds reasoning in real information and enables course-correction mid-reasoning.
- **Results:** +10–34% on HotpotQA, FEVER, WebShop vs CoT alone.

### ReWOO (Xu et al., 2023)
- **Paper:** "ReWOO: Decoupling Reasoning from Observations for Efficient Augmented Language Models" (arXiv:2305.18323)
- **Improvement over ReAct:** Pre-plan all tool calls upfront (a "Planner"), execute them in parallel (a "Worker"), then synthesize (a "Solver"). Reduces token usage vs interleaved ReAct.

### Toolformer (Schick et al., 2023)
- **Paper:** "Toolformer: Language Models Can Teach Themselves to Use Tools" (arXiv:2302.04761)
- LLMs can learn when to call tools based on context. In our MCP architecture, the agent already decides when to call tools — the enhancement is making those calls visible in the DAG.

---

## Core Concept: Node Type Taxonomy

Extend `DeliberationNode` with a formal `NodeType`:

```rust
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub enum ThoughtNodeType {
    /// Pure reasoning step (default, existing behavior)
    Thought,

    /// A planned tool call: records what tool to call and with what parameters
    Action {
        tool_name: String,
        parameters: serde_json::Value,
        status: ActionStatus,
    },

    /// The result of a completed action node
    Observation {
        action_node_id: String,     // Which action produced this
        result: serde_json::Value,  // Tool return value
        grounding_quality: f64,     // How relevant/useful was this observation? [0,1]
    },

    /// Reflection after seeing an observation — updates beliefs
    Reflection {
        observation_node_id: String,
        belief_updates: Vec<String>,  // What changed after seeing this observation
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ActionStatus {
    Planned,     // Tool call planned but not yet executed
    Submitted,   // Tool call submitted, awaiting result
    Complete,    // Result received (links to Observation node)
    Failed { error: String },
}
```

Add `node_type: ThoughtNodeType` to `DeliberationNode` (default: `Thought`).

---

## New Tool: `register_external_tool`

Allows the session to know about available tools for planning:

```json
{
  "name": "register_external_tool",
  "description": "Register an external tool (web search, code executor, database query, etc.) as available within this deliberation session. Registered tools can be referenced in Action nodes and used in ReAct/ReWOO reasoning patterns.",
  "parameters": {
    "deliberation_id": "string",
    "tool_name": "string — Unique name for this tool",
    "description": "string — What this tool does",
    "input_schema": "object? — JSON Schema of tool parameters",
    "availability": "string? — 'available' | 'requires_confirmation' | 'read_only'"
  }
}
```

---

## New Tool: `add_action_node`

```json
{
  "name": "add_action_node",
  "description": "Add an Action node to the reasoning graph — a planned external tool call that the agent intends to make as part of the reasoning process. The Action node will be linked to an Observation node once the tool result is available.",
  "parameters": {
    "deliberation_id": "string",
    "parent_thought_node_id": "string",
    "tool_name": "string — Which external tool to call",
    "tool_parameters": "object — Parameters to pass to the tool",
    "reasoning": "string — Why this tool call is needed (the Thought that motivates the Action)"
  }
}
```

---

## New Tool: `submit_tool_result`

Human-in-the-loop or automated callback when a tool returns its result:

```json
{
  "name": "submit_tool_result",
  "description": "Submit the result of an external tool call back into the reasoning graph. Creates an Observation node linked to the corresponding Action node. The agent should then call add_thought_node or generate_critique to reflect on the observation.",
  "parameters": {
    "deliberation_id": "string",
    "action_node_id": "string — The Action node this result corresponds to",
    "result": "any — The tool's return value",
    "grounding_quality": "number? — How useful/relevant was this result? [0.0, 1.0]",
    "source_url": "string? — If result came from a web source, cite it"
  }
}
```

---

## ReWOO Planning Tool: `plan_tool_calls`

Plan all required tool calls upfront (ReWOO planner phase):

```json
{
  "name": "plan_tool_calls",
  "description": "Create a pre-planned sequence of tool calls needed to ground the current reasoning. This is the ReWOO 'Planner' phase: analyze the problem, identify all information gaps, and create Action nodes for each gap before executing any tool. Enables parallel tool execution.",
  "parameters": {
    "deliberation_id": "string",
    "root_node_id": "string",
    "identified_gaps": "array of objects — [{gap_description, tool_to_use, tool_params}]"
  }
}
```

---

## ReAct Thought-Action-Observation Pattern

The canonical ReAct cycle in the DAG:

```
[Thought node]: "I need to verify the claim that X. I will search for recent papers."
        ↓ (parent link)
[Action node]: tool=web_search, params={query: "X evidence 2024 2025"}
        ↓ (action→observation link via submit_tool_result)
[Observation node]: result={snippets: ["Paper Y shows...", "Study Z confirms..."]}
        ↓ (parent link)
[Reflection node]: "Based on the search: Y supports the claim, Z partially contradicts it.
                    Updating belief: X is likely true with moderate confidence."
        ↓ (parent link)
[Thought node]: "Given the evidence, my revised conclusion is..."
```

This creates a fully auditable trace of *why* the agent believes what it believes.

---

## Integration with `verify_thoughts`

Currently `verify_thoughts` evaluates caller-supplied evidence. With ReAct:
1. Agent creates Action nodes for each piece of evidence to gather
2. Agent executes tool calls and uses `submit_tool_result` to inject results
3. `verify_thoughts` is called with the Observation node IDs as evidence references
4. Verification report links to actual tool results in the DAG

This makes verification **auditable**: anyone reviewing the `export_reasoning_audit` can see exactly what evidence was gathered and how.

---

## Prompt: `react-reasoning-pack`

```
REACT REASONING GUIDE: Synergizing Thought and Action

The ReAct pattern interleaves three node types:
T (Thought) — Reasoning about the problem
A (Action) — Tool calls to gather information
O (Observation) — Tool results, integrated into reasoning

WHEN TO CREATE AN ACTION NODE:
• You need to verify a specific factual claim
• You need current information (web search)
• You need to run code to test a hypothesis
• You need to look up documentation
• You need to query a database

PATTERN:
1. T: "I believe X, but I should verify Y specifically."
2. A: Call tool T with parameters P
3. O: Record what tool returned
4. T: "Given O, my updated belief is..."

REWOO VARIANT (more efficient for complex tasks):
1. Plan ALL tool calls upfront (plan_tool_calls)
2. Execute all in parallel
3. Synthesize all observations together

Avoid: reasoning in a vacuum when verification is possible.
```

---

## Session State Changes

```rust
// Add to DeliberationSession
pub registered_tools: Vec<RegisteredTool>,
pub action_nodes: Vec<String>,          // IDs of all Action-type nodes
pub pending_observations: Vec<String>,  // Action nodes awaiting results
pub react_mode: ReactMode,

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisteredTool {
    pub name: String,
    pub description: String,
    pub input_schema: Option<serde_json::Value>,
    pub availability: ToolAvailability,
    pub call_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ReactMode {
    Disabled,
    ReAct,     // Interleaved thought-action
    ReWOO,     // Planner-worker-solver separation
}
```

---

## Success Criteria

- [ ] `ThoughtNodeType` enum added to `DeliberationNode`
- [ ] `register_external_tool` tool functional
- [ ] `add_action_node` creates properly-typed Action nodes in DAG
- [ ] `submit_tool_result` creates Observation nodes linked to Action nodes
- [ ] `plan_tool_calls` creates multiple Action nodes for ReWOO pattern
- [ ] `verify_thoughts` can accept Observation node IDs as evidence references
- [ ] `react-reasoning-pack` prompt accessible
- [ ] `export_reasoning_audit` shows full Thought→Action→Observation chains
- [ ] No regressions on existing Thought-only flows

---

## Challenges

| Challenge | Mitigation |
|-----------|------------|
| Tool results can be very large | Store summary in node, full result in `provenance.external_data` |
| Pending observations block progress | Allow continuing reasoning in parallel; Observation arrives async |
| Circular tool calls (tool A calls B calls A) | Detect in `register_external_tool` via dependency tracking |
| Adversarial tool results (injection via tool output) | Apply existing prompt-injection sanitization to all tool results |

---

## References

- ReAct: arXiv:2210.03629 (in SOURCES.md) — "ReAct: Synergizing Reasoning and Acting in Language Models"
- ReWOO: arXiv:2305.18323 — "ReWOO: Decoupling Reasoning from Observations"
- Toolformer: arXiv:2302.04761 — "Language Models Can Teach Themselves to Use Tools"
- RARR: arXiv:2210.08726 (in SOURCES.md) — "Retrieval and Re-ranking for Attribution"
