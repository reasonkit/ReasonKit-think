# Tool Packs

Resource URI: `reasoning://config/tool-packs`

ReasonKit Think selects one immutable tool router at process startup:

| Pack | Count | Purpose |
| --- | ---: | --- |
| `core` | 13 | Default agent-native authoring and fail-closed governance path. |
| `standard` | 33 | Core plus everyday Explore, Map, Sketch, replay, tuning, and resource helpers. |
| `full` | 47 | Complete compatibility surface, including legacy and specialist integrations. |

Set `REASONKIT_TOOL_PACK` in the MCP server environment. Unset or empty means
`core`. An invalid value writes a warning to stderr and uses the safe core
fallback. Restart the stdio process after changing it.

Use `REASONKIT_TOOL_PACK=full` to restore the complete pre-pack tool surface.
The resource returns the active/default pack, exact ordered membership of every
pack, counts, restart requirement, and compatibility rollback instruction. It
never returns environment values or secrets.

The `full` pack retains the experimental `think_query` name for client contract
compatibility. Until a production memory ingestion and retrieval provider is
bound, it returns `experimental_memory_unavailable` and performs no retrieval.
