# YamataHub

Contract-driven, headless local development OS (`yamata` CLI).

- **In-Repo Declarative Truth (`.yamata/`)**: Plaintext `intents/*.md`, `clauses/*.toml`, and protected `checks/*.toml`.
- **Checkout-Immune External Runtime State**: Atomic snapshots, short-lived OS locks, `input_digest` × `artifact_digest` 5-stage fencing, and `1 Attempt = 1 External Worktree` with `UNIT.md` offline human handover.
- **Universal Executor Protocol**: Unifies `human`, local CLIs (`codex`, `claude`, `agy`), and remote iterative bridges (`superbot`, `Cloudflare Workers`).
