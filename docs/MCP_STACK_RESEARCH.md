# MCP stack and product opportunity research

- Status: v0.2 implementation basis
- Reviewed: 2026-08-23
- Scope: official MCP, Rust SDK, Registry, distribution, and adjacent reference
  implementations

## Product conclusion

ReasonKit Think should not compete for the longest scratchpad. Its durable OSS
position is the reasoning governance layer for agents: the host authors the
semantic work, while the server records structure, applies evidence and
authorship gates, routes unsafe conclusions away from `PROCEED`, and exports an
artifact another human or agent can inspect.

The v0.2 release candidate therefore prioritizes a small complete default
surface, protocol compatibility, truthful provider boundaries, transactional
governance, adversarial contract tests, and verifiable packaging. More reasoning
paradigms are lower value until the daily decision workflow is easy to adopt.

## Primary-source findings

| Signal | Product implication | v0.2 response |
| --- | --- | --- |
| The official Sequential Thinking reference exposes one tool and describes a dynamic reflective problem-solving process. | One-tool discoverability is the adoption benchmark; copying the scratchpad does not create a wedge. | Default to a complete 13-tool core and keep 33/47-tool packs explicit. |
| MCP tools can return `structuredContent`, while text content remains useful for compatibility. | Governance results should be machine-readable without abandoning older hosts. | Common handler results return the same JSON in structured and text forms; pre-handler SDK errors remain framework-owned. |
| The official Rust SDK is the protocol implementation boundary and evolves with MCP revisions. | SDK drift is product and security debt, not merely dependency hygiene. | Upgrade to `rmcp` 3.1.4 and test five protocol revisions over stdio. |
| The MCP Registry accepts Cargo package metadata and validates `server.json` against a published schema. | Discovery claims should be reproducible before any live Registry claim is made. | Validate the exact 0.2.0 package and Registry manifest in CI; do not claim publication yet. |
| Cargo packages from the manifest include-list, and `cargo publish --dry-run` verifies the packaged crate. | The release artifact, not the worktree, is the supply-chain unit users receive. | Root-anchor the include-list and gate the exact ten-file archive. |
| cargo-dist can generate native release artifacts from checked configuration. | Prebuilt binaries can remove Rust-toolchain friction, but release automation must not be speculative. | Validate a workflow-free cargo-dist manifest now; add publishing only with explicit release authority. |
| MCP Apps provides a standard path for interactive UI attached to MCP tools. | A graph viewer can become a progressive enhancement without turning the project into a separate web product. | Defer to a read-only audit/graph viewer after the protocol is stable. |

Primary references:

- [MCP tools specification](https://modelcontextprotocol.io/specification/draft/server/tools)
- [Official MCP Rust SDK](https://github.com/modelcontextprotocol/rust-sdk)
- [Official Sequential Thinking server](https://github.com/modelcontextprotocol/servers/blob/main/src/sequentialthinking/README.md)
- [MCP Registry quickstart](https://modelcontextprotocol.io/registry/quickstart)
- [Registry Cargo package type](https://github.com/modelcontextprotocol/registry/blob/main/docs/modelcontextprotocol-io/package-types.mdx)
- [Cargo package and publish reference](https://doc.rust-lang.org/cargo/reference/publishing.html)
- [cargo-dist documentation](https://axodotdev.github.io/cargo-dist/)
- [MCP Apps SDK](https://github.com/modelcontextprotocol/ext-apps)
- [cargo-audit documentation](https://github.com/rustsec/rustsec/blob/main/cargo-audit/README.md)

## Verified repository reality

- The server has 47 compatibility tools, 11 prompts, and native resources.
- The ten-stage ReasonKit pipeline already emits structured contracts, stage
  gates, blockers, and host `agent_tasks`; it is not merely a list of labels.
- Semantic model and retrieval execution remain deliberately unavailable unless
  a real provider is bound. Heuristic output carries provenance.
- The dominant engineering risk was concentrated state logic in `src/main.rs`
  plus wire-level adoption friction, not a lack of reasoning modes.
- The v0.2 contract tests cover exact tool-pack discovery, schema shape, five
  protocol versions, and eight planted governance bypasses.

## Sequenced opportunity map

### v0.3: evidence-native coding workflows

1. Add typed evidence packets for `git_diff`, `test_log`, `ci_check`,
   `file_excerpt`, `issue_comment`, and `web_source`, with explicit provenance
   and conservative defaults.
2. Ship one excellent code-review/release-gate workflow that exports a PR-ready
   Markdown audit and refuses approval on unresolved critical claims.
3. Add session import/export and a stable graph resource in JSON, Mermaid, and
   DOT forms.
4. Move tool, engine, protocol, and state domains out of `main.rs` without
   changing the single-crate or public MCP contracts.
5. Benchmark core-pack tool-call efficiency and governance accuracy against a
   no-MCP baseline and a scratchpad baseline using planted failures.

Exit signal: a new host can complete a source-backed PR go/no-go flow and use
the exported audit without hand-editing it.

### v0.4: opt-in depth

1. Bind a real retrieval provider for evidence lookup; never silently fall back
   to empty or fabricated results.
2. Add optional embedding-based diversity and model-backed expansion/scoring
   with provider identity, cost, and provenance on every output.
3. Add SQLite behind an optional feature for large histories and cross-session
   failure-pattern analysis; retain JSON as the zero-dependency default.
4. Prototype a read-only MCP Apps graph/audit viewer.
5. Add streamable HTTP only after multi-user demand justifies authentication,
   tenancy, rate-limit, and deployment complexity.

### v1.0: stable governance protocol

1. Freeze core tool contracts, resource URIs, error codes, and tool-pack SemVer
   rules.
2. Publish a host compatibility matrix and threat model covering prompt
   injection, evidence spoofing, redaction, oversized payloads, and replay.
3. Require migration fixtures for persisted sessions and independent release
   certification for package, Registry, native binaries, and protocol behavior.

## Measurement contract

Track evidence rather than feature count:

- median install-to-first-audit time;
- tool calls required for the core decision path;
- critical planted claims that remain `DATA_DEFICIT`;
- unsafe consensus attempts rejected with `consensus_blocked`;
- audits usable as PR/ADR artifacts without editing;
- compatibility pass rate by host and MCP protocol revision;
- package-to-source reproducibility and advisory-warning count.

## Guardrails

- No implicit server-side LLM.
- No fabricated retrieval or semantic confidence.
- No new paradigm merely to increase tool count.
- No HTTP service before an authenticated multi-user requirement exists.
- No live publication, Registry, or benchmark claim without current evidence.
