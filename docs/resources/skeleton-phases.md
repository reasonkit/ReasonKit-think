# Resources: Skeleton-of-Thought Phases

## `reasoning://session/{id}/skeleton-phases`

Returns all Skeleton-of-Thought phase records for a deliberation.

Payload:

- `deliberation_id`
- `phase_count`
- `phase_ids`
- `skeleton_phases`

## `reasoning://session/{id}/skeleton-phase/{phase_id}`

Returns one phase record.

Phase fields:

- `phase_id`
- `source_node_id`
- `state`
- `style`
- `suitability`
- `skeleton_node_ids`
- `elaboration_node_ids_by_skeleton`
- `prompt_pack`
- `score_run_ids`
- `checkpoint_ids`
- `merge_node_id`
- `analysis`

These resources are read-only and are also embedded in audit and memory snapshot
payloads.

