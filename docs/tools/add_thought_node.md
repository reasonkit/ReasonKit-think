# Tool: add_thought_node

## Purpose

Directly inject an agent-authored thought node into the reasoning graph. This allows the LLM to supply custom reasoning content and manually control its position within the DAG, supporting arbitrary linkage to parent nodes via typed edges.

## Input

- `deliberation_id`: string (required)
- `content`: string (required) - The actual reasoning text or logic.
- `parent_node_id`: string (optional) - The ID of the node this thought extends.
- `edge_kind`: string (optional) - The type of relationship to the parent (`supports`, `conflicts`, `depends_on`, `refines`). Defaults to a generic parent-child relationship.
- `edge_note`: string (optional) - A note providing rationale for the edge.
- `branch_id`: string (optional) - Custom identifier for grouping related thoughts.
- `tags`: array of strings (optional) - Custom metadata tags.
- `add_to_frontier`: boolean (optional) - If `true` (default), adds the new node to the active frontier for further expansion.

## Output

- `node_id`: string - The generated ID for the newly inserted thought node.
- `frontier_nodes`: array of strings - The updated active frontier.
- `analysis`: provenance and limitation metadata.

## Behavior

- Automatically tags the node with `agent-authored` to distinguish it from heuristic/system-generated scaffolds.
- Validates the requested edge (if any) to prevent cycles on strict edges like `depends_on` and `refines`.
- Enforces session budgets for total nodes and edges.

## Errors

- Unknown deliberation ID or parent node ID.
- Graph cycle detected for strict edge types.
- Budget exhaustion (nodes/edges).
- Empty content provided.
