# YamataHub

Contract-driven, headless local development OS (`yamata` CLI).

- **In-Repo Declarative Truth (`.yamata/`)**: Plaintext `intents/*.md`, `clauses/*.toml`, and protected `checks/*.toml`.
- **Checkout-Immune External Runtime State**: Atomic snapshots, short-lived OS locks, `input_digest` × `artifact_digest` 5-stage fencing, and `1 Attempt = 1 External Worktree` with `UNIT.md` offline human handover.
- **Universal Executor Protocol**: Unifies `human`, local CLIs (`codex`, `claude`, `agy`), and remote iterative bridges (`superbot`, `Cloudflare Workers`).

## External store recovery

On a local filesystem with atomic same-directory replacement, the commit point is
the rename to `state/current.json`. A writer killed before that rename leaves
the previous pointer authoritative. Unreferenced snapshots are skipped on retry.
Files are synced, but directory entries are not. This covers process termination
only. OS crashes and power loss are outside the guarantee.

All writers must use the same `locks/state.lock`. Unix uses exclusive `flock`.
Windows uses `share_mode(0)` instead of a `LockFileEx` byte-range lock because
writers only need exclusive access to the entire dedicated lock file. Competing
write opens retry until timeout. Closing the handle or terminating the process
releases the lock. Never delete the lock file while a writer may be running.

Back up the project directory with all writers stopped. If the pointer is
missing or invalid, stop all clients and preserve the damaged directory.
Restore the last known committed `current.json` and its matching snapshot from
a consistent backup. Reopen to validate the filename, sequence and project ID.
Reconcile any work since that backup before restarting clients. Never infer a
commit from the highest sequence or a temporary pointer. Without trusted
commit evidence, keep the store offline. If first initialization was interrupted,
only start fresh after independently confirming no work was ever committed
and moving the entire failed project directory aside.
