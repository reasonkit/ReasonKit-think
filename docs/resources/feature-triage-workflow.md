# Resource: reasoning://workflows/feature-triage

Machine-readable workflow for evaluating TODO feature files with ReasonKit Think.

Critical boundary:

ReasonKit Think does not read local files, directories, URLs, repositories, or
`@mentions`. The calling AI agent must gather source material first with host
filesystem/search tools, then pass extracted facts and evidence into
`run_thinking_mode`.

Use this when a user asks for Auto mode followed by Map mode over a feature list.

Expected sequence:

1. Use host tools to list and read feature files.
2. Extract grounded fields from each file: path, title, tier, priority, status,
   effort, dependencies, problem statement, implementation notes, and direct
   excerpts.
3. Call `run_thinking_mode` with `mode: "Auto"` on the extracted packet.
4. Call `run_thinking_mode` with `mode: "Map"` on the same packet to map
   dependencies, conflicts, feasibility, impact, and recommendation.
5. Report the winner, runner-up, rejected alternatives, evidence gaps, and route
   decision.

Do not let ReasonKit invent the feature list. Missing file data must become
`DATA_DEFICIT`.
