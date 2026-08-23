# run_thinking_mode

`run_thinking_mode` is the recommended first tool for ReasonKit Think.

It executes one user-facing Thinking Mode as a complete audited workflow:

- `Auto`: route the intent and adaptively choose an execution path.
- `Quick`: produce a concise reasoning audit without exposing raw hidden chain-of-thought.
- `Explore`: branch, score, prune, verify, and audit.
- `Map`: branch, link graph relationships, merge, distill, verify, and audit.
- `Sketch`: create a Skeleton-of-Thought outline, elaborate sections, verify, and audit.
- `Test`: classify claims, mark evidence gaps, run governance, and return a route.

## Input

```json
{
  "intent": "Compare the implementation paths, verify risky claims, and return a route decision.",
  "mode": "Auto",
  "profile": "balanced",
  "expand_count": 4,
  "beam_width": 2,
  "claims": [
    {
      "claim": "The recommended path has enough evidence to proceed.",
      "critical": true,
      "evidence": []
    }
  ]
}
```

## Fields

- `intent`: Required. Natural-language target.
- `mode`: Optional. Accepts `Auto`, `Quick`, `Explore`, `Map`, `Sketch`, `Test`, and aliases such as `Autopilot`, `Sprint`, `Brainstorm`, `Architect`, `Blueprint`, or `Red Team`.
- `session_id`: Optional caller label.
- `goal`: Optional explicit deliberation goal. Defaults to `intent`.
- `constraints`: Optional constraints to attach to the deliberation.
- `profile`: Optional `quick`, `balanced`, `deep`, or `paranoid`.
- `expand_count`: Optional branch/skeleton count.
- `beam_width`: Optional prune width for Explore/Map.
- `claims`: Optional claims with caller-supplied evidence.
- `policy_override`: Optional verification strictness.
- `force`: Optional override for Sketch suitability blocking.

## Compatibility Notes

MCP clients sometimes stringify values that are naturally arrays, integers, or
booleans. `run_thinking_mode` accepts these common shapes:

- `constraints` as an array, a JSON-stringified array, or a bullet/semicolon list.
- `expand_count` and `beam_width` as numbers or numeric strings.
- `force` as a boolean or strings such as `"true"`, `"yes"`, or `"1"`.

For lower-level graph tools, node references may be real `node_id` values or
friendly references:

- `frontier`: current frontier/leaves.
- `root`: initial root node(s).
- `1`, `2`, `3`: 1-based creation-order indexes.

Prefer `run_thinking_mode` for first calls. It avoids the most common lower-level
mistakes: passing `goal` instead of `intent`, confusing quick-thinking numbers
with deliberation graph node IDs, and manually JSON-stringifying arrays.

`run_thinking_mode` reasons over the intent, constraints, and claims supplied by
the caller. It does not read local files, directories, URLs, repositories, or
`@mentions`. For feature/TODO ranking, gather the file excerpts first with host
tools, then pass that source packet into Auto and Map mode. See
`reasoning://workflows/feature-triage`.

## Output

The result always includes:

- `user_mode`: mode requested by the caller.
- `executed_mode`: concrete mode used after Auto routing.
- `mode_contract`: user-facing contract for the requested mode.
- `executed_mode_contract`: contract for the mode that actually ran.
- `deliberation_id`: session id for resource reads.
- `routed`: router plan and suggested calls.
- `executed_tools`: workflow steps actually run.
- `verified_summary`: verified/source-conflict/data-deficit counts.
- `route_decision`: governance route.
- `policy_blocked`: whether unresolved critical evidence blocked confidence.
- `audit_id`: exported audit artifact id.

The returned graph can contain heuristic scaffolds. Follow `next_action` and
submit the host's actual analysis through `add_thought_node` before requesting
an allowed `consensus_answer`; a root goal or scaffold is never a consensus
candidate.

Mode-specific fields appear under `quick`, `explore`, `map`, `sketch`, or `test`.

## Behavior Contract

- Missing evidence becomes `DATA_DEFICIT`.
- Contradictory evidence becomes `SOURCE_CONFLICT`.
- Heuristic output is labeled in `analysis`.
- Raw hidden chain-of-thought is not exposed.
- `Test` is claim verification and governance; it does not run shell commands or project test suites.

## Common Calls

Auto:

```json
{
  "intent": "Use Auto to choose the right reasoning path and return an auditable recommendation."
}
```

Explore:

```json
{
  "mode": "Explore",
  "intent": "Compare three migration options, score tradeoffs, and prune weak branches."
}
```

Map:

```json
{
  "mode": "Map",
  "intent": "Map dependencies, conflicts, and merged release plan."
}
```

Sketch:

```json
{
  "mode": "Sketch",
  "intent": "Sketch the architecture, implementation, tests, docs, and release sections before expanding."
}
```

Test:

```json
{
  "mode": "Test",
  "intent": "Verify these release claims and return a go/no-go route.",
  "claims": [
    {
      "claim": "All critical claims have independent evidence.",
      "critical": true,
      "evidence": []
    }
  ]
}
```

Full JSON-RPC request examples are available in `examples/`:

- `examples/run-thinking-mode-auto.json`
- `examples/run-thinking-mode-explore.json`
- `examples/run-thinking-mode-sketch.json`
- `examples/run-thinking-mode-test.json`
