## Outcome

Describe the user-visible result and why the change is needed.

## Contract impact

- [ ] No public MCP behavior changes.
- [ ] Tool-pack inventory and `evals/tool-packs.json` are synchronized.
- [ ] Evidence, provider, and fail-closed boundaries remain explicit.
- [ ] Persistence, audit, and compatibility effects are documented.

## Verification

List exact commands and results. For behavior changes, include the failing test
observed before the implementation and its passing result afterward.

- [ ] `just check`
- [ ] `just eval` when protocol, schema, routing, or governance changed
- [ ] `just audit` when dependencies changed
- [ ] Documentation and examples match the implemented behavior
- [ ] No secrets, local absolute paths, generated caches, or private artifacts
