# Dependency audit policy

CI runs `cargo audit --deny warnings`. Vulnerabilities, unmaintained packages,
unsound advisories, and yanked dependencies all fail the gate.

The v0.2 dependency cleanup removed the dormant `reasonkit-mem` integration.
Production never populated its hot cache, while the dependency pulled 199
additional locked packages and all eight prior audit warnings. The
compatibility-only `think_query` tool remains discoverable in the full pack but
now returns `experimental_memory_unavailable`; it performs no retrieval and
cannot create a successful-looking empty result.

Current lockfile expectation: `cargo audit --deny warnings` exits successfully
with zero warnings. A future memory provider must restore retrieval only with a
real population path, provenance, contract tests, and a warning-clean graph.
