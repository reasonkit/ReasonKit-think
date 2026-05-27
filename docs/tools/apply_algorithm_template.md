# Tool: apply_algorithm_template

## Purpose

Apply an algorithm template to scaffold rigorous computational thinking within a deliberation session. This tool constrains the deliberation DAG to follow known algorithmic patterns, emitting structured template-specific nodes with ordered execution constraints (`depends_on` edges).

## Input

- `deliberation_id`: string (required)
- `root_node_id`: string (required) - The node where the algorithm branches off.
- `template`: string (required) - The algorithm pattern to enforce. Valid options include:
  - `Binary Search`
  - `Divide-and-Conquer`
  - `Proof by Contradiction`
  - `Induction`
  - `Means-Ends Analysis`
  - `Dynamic Programming`
- `auto_expand`: boolean - If `true`, the tool automatically expands the template to generate all child template nodes. If `false`, it generates only the root template node, expecting the agent to expand incrementally via `expand_thoughts`. Defaults to `true`.

## Output

- `deliberation_id`: string
- `template_applied`: string
- `created_node_ids`: array of strings - IDs of the newly scaffolded algorithm nodes.
- `frontier_nodes`: array of strings - The updated active frontier.
- `analysis`: provenance and limitation metadata.

## Behavior

- Structurally enforces reasoning stages. For example, `Binary Search` creates nodes for `lower_bound`, `upper_bound`, `midpoint_probe`, and `predicate_evaluation` in a strict causal sequence.
- Validates node and edge budgets before applying the template.
- Emits `analysis.mode = heuristic`.

## Errors

- Unknown deliberation ID or root node ID.
- Budget exhaustion (nodes/edges).
- Invalid template name.
