# Legacy V1 Tools

The ReasonKit Think MCP server includes support for V1 legacy tools. These tools are retained for backward compatibility with clients that rely on the simpler, linear Sequential Thinking interface, but they do not participate in the advanced DAG-based tracking, routing, and quality governance offered by V2 tools.

## Supported Tools

### `sequentialthinking_tools`
- **Purpose**: Record one step of sequential reasoning. Acts as a lightweight scratchpad without pretending to perform semantic reasoning for the caller.
- **Input**: `thought`, `thought_number`, `total_thoughts`, `next_thought_needed`, etc.
- **Output**: The updated sequence history and validation responses.

### `get_thinking_history`
- **Purpose**: Return recorded thoughts for a V1 session.
- **Input**: `session_id`, `limit` (optional).
- **Output**: Arrays of prior thoughts and sequence history.

### `clear_thinking_history`
- **Purpose**: Clear recorded sequential-thinking history for one session or globally.
- **Input**: `session_id` (optional), `all_sessions` (optional).
- **Output**: Confirmation of state clearing.

## Best Practices
- Agents adopting the latest capabilities of ReasonKit Think should transition to `start_deliberation`, `add_thought_node`, and the formal Graph-of-Thoughts (GoT) pipeline tools.
- Legacy V1 nodes are isolated in a separate store (`ThinkingStore`) and do not interface with `DeliberationStore` artifacts (verification matrices, assumption ledgers, or route decisions).
