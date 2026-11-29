# ADR 0009: Graceful shutdown on SIGINT/SIGTERM

**Status:** Accepted (2026-07-07)

## Context

The bot receives SIGTERM under a process supervisor and SIGINT when stopped
interactively. It should close its shards before exiting.

## Decision

- Spawn the shard runner in a task, keep a `shard_manager` clone, wait on a `shutdown_signal()` future that resolves on **Ctrl+C or (Unix) SIGTERM** via `tokio::select!`, then `shard_manager.shutdown_all().await` and join the runner. Implemented in `src/bot/mod.rs`.
- Release profile must NOT set `panic = "abort"`: a panic in one command handler must stay contained in its tokio task instead of killing the process.

## Consequences

- Clean disconnect: Discord marks the bot offline immediately; in-flight events finish.
- The panel and activity workers stop and are joined through the same shutdown path.
