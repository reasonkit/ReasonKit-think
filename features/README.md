# Feature records

Files under `done/` and `todo/` are planning records. Their directory is the
record's editorial state, not an authoritative claim about the current runtime.
Use this truth order when the sources disagree:

1. Source behavior and executable tests.
2. Exact discovery surfaces in `evals/tool-packs.json`.
3. These feature records.

[`manifest.json`](manifest.json) inventories every ID-bearing record. The
community contract test rejects missing paths, duplicate IDs, state-directory
mismatches, and headings that disagree with filenames.

## Known overlap with the runtime

| Record | Review | Current boundary |
| --- | --- | --- |
| T2-2A | Partial overlap | `apply_algorithm_template` creates deterministic scaffolds; it is not model-backed AoT. |
| T2-2C | Partial overlap | `mcts_select_path` searches existing scored nodes without LLM rollouts. |
| T2-2D | Partial overlap | `refine_thoughts` applies caller-supplied critique; it is not an autonomous Reflexion loop. |
| T2-2E | Partial overlap | ReAct action and observation records exist, while the host still executes external tools. |
| T2-2F | Proposal | No dedicated articulation or duck-panel tool is currently advertised. |
| T3-3B | Partial overlap | Pipeline critique stages exist, but the proposed shadow-session protocol does not. |
| T3-3C | Partial overlap | The Socratic reasoning pattern exists; dedicated question state and tools do not. |
| T6-6B | Partial overlap | Failure patterns can be detected, persisted, and queried; the broader proposal remains a planning record. |
| T7-P01–P10 | Partial overlap | `run_reasonkit_pipeline` supplies deterministic stage artifacts, not every acceptance criterion in the ten proposals. |

Before moving a record, compare its acceptance criteria with tests and the
pack-aware runtime contract. A matching tool name alone is not completion
evidence.
