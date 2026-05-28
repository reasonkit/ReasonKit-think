---
description: Public OSS boundary, secret handling, commit privacy, and supply-chain safety.
globs: "**/*"
alwaysApply: false
---

# Security and OSS Boundary

This is a public FOSS repo (`reasonkit-think` / `ReasonKit-think`). Keep private ReasonKit umbrella material out.

Never commit:

- `.env` files or local MCP configs with secrets.
- `REASONKIT_WEB_BEARER_TOKEN`, API keys, or provider credentials.
- Taskwarrior/Timewarrior data.
- Handoff prompts or private planning docs.
- Business strategy or internal hostnames.
- Local absolute paths like `/home/*` in docs or examples.
- Private infrastructure notes or non-public security reports.

Commit privacy preflight:

```bash
git diff --cached --name-only
git diff --cached --name-only | rg -n "business/|knowledge/|security/|orchestrator/|crews/|analytics/|handoff|private|internal"
git diff --cached | rg -n "task [0-9]+|Taskwarrior|timew|/home/|\.task/|handoff|private plan|internal hostname|SECRET|TOKEN|API_KEY|BEARER"
git config user.name
git config user.email
```

OSS commit author:

```text
Len P. van der Hof <Lenvanderhof@ReasonKit.sh>
```

MCP-specific security:

- Do not add tools that execute arbitrary shell commands from client input.
- Sanitize/redact untrusted content in reasoning nodes when injection patterns are detected.
- Fail closed on unconfigured model/retrieval providers — document required env vars in tool errors.
- Example client JSON under `examples/client-configs/` must use placeholder paths, not real home directories.

Supply-chain rules:

- Prefer crates.io releases for `reasonkit-think-mcp` distribution.
- Pin `rmcp` to tested minor versions; read `docs/MCP_STACK_RESEARCH.md` when bumping SDK.
- Do not add dependencies without checking license (Apache-2.0) and maintenance posture.
- Avoid curl-pipe-shell installers in documentation; prefer `cargo install reasonkit-think-mcp` or `cargo build --release`.
