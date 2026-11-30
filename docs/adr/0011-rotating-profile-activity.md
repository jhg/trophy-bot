# ADR 0011: Retain rotating profile activity

**Status:** Accepted (2026-11-27); implemented in `src/bot/profile_activity.rs`

## Context

The Node bot rotates a `Watching` activity on its Discord profile. One of the
eight themes invites users to `/invite`; the rest show bot usage or a short
slogan. It sends no channel messages. The Rust rewrite originally did not set a
profile activity. Node chooses themes randomly and reads historical quick.db
counters that can drift from live totals.

## Decision

- Keep the startup activity, 10-second initial wait, 60-second update interval,
  and `/invite` promotion. The nine themes include a brief acknowledgment of
  support from lenorix.com.
- Cycle through the themes in a fixed order so each appears regularly. Keep
  the legacy English wording where the underlying metric has the same meaning.
  Activity is global and always English, so its texts and order live together
  in `src/bot/profile_activity.rs`, outside the per-interaction Fluent catalog.
- Use live normalized-data counts for trophies and awards, the existing
  command-run counter, gateway cache counts for servers and users, and process
  uptime. Do not use historical trophy and award counters as current totals.
- Own one activity task for the process and stop it on graceful shutdown.
  A failed statistic read is logged and does not stop later updates.

## Consequences

The quiet promotional profile remains visible after migration. Counts reflect
the Rust data model. Activity order is predictable, and the background task
cannot outlive the bot's normal shutdown.
