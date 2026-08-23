# Contract evaluations

`tool-packs.json` is the exact discovery contract for the lexical `core` (13),
`standard` (33), and `full` (47) tool packs. `run_contract_evals.py` starts a
fresh stdio server for every tool-pack/protocol pair, validates typed schemas,
and then enforces eight adversarial governance checks: evidence-free assumption
verification, conflicting assumption criticality, normalized-claim criticality
downgrades, checkpoint routing, blocker-only consensus errors, unknown pipeline
stages, call-scoped policy overrides, and scaffold-only convergence.

Run the deterministic unit layer first:

```sh
just unit
```

Run the live release-binary matrix after the protocol and governance changes
are integrated:

```sh
just eval
```

The live matrix covers `2024-11-05`, `2025-03-26`, `2025-06-18`,
`2025-11-25`, and `2026-07-28`. It is intentionally a cross-stream gate: a
baseline binary without `REASONKIT_TOOL_PACK` or the fail-closed governance
repairs will fail. Use `--surface-only` only for focused discovery diagnosis;
CI runs the complete evaluation.
