# Trophy Bot documentation

Documentation for the Rust rewrite of Trophy Bot. Legacy behavior in the specs was validated against the Node.js source and production data. Superseded draft documents have been removed. Spec citations (`file.js:line`) map to the copy under `TrophyBot-Copy/`.

## Structure

- **[adr/](adr/README.md)** — Architecture Decision Records: design and architecture decisions for the Rust bot, numbered and immutable once accepted.
- **[specs/](specs/)** — Validated functional specifications: what the legacy bot ACTUALLY does (cited to JS `file:line`), its bugs and quirks, and what the Rust implementation must keep or change.

## Specs

| File | Scope |
|---|---|
| [specs/commands-utility.md](specs/commands-utility.md) | /about /forgetme /help /imsafe /invite /ping /stats /suggest /support (+dead /language) |
| [specs/commands-trophy-management.md](specs/commands-trophy-management.md) | /create /edit /delete /award /revoke /clear /details |
| [specs/commands-admin.md](specs/commands-admin.md) | /export /panel /permissions /rewards /settings |
| [specs/commands-user.md](specs/commands-user.md) | /leaderboard /show /trophies (+dead /trophystats) |
| [specs/core-behaviors.md](specs/core-behaviors.md) | globals.js shared functions, events, dispatch/permission flow, background tasks |
| [specs/data-model-legacy.md](specs/data-model-legacy.md) | quick.db JSON structures, verified production statistics, data anomalies |
| [specs/migration-import.md](specs/migration-import.md) | Legacy → normalized DB import algorithm, validation report, cutover runbook |
| [specs/rust-parity-plan.md](specs/rust-parity-plan.md) | Master remediation plan: command parity table, every defect → its fix (F1–F37), intentional deltas, acceptance criteria |
| [specs/schema.md](specs/schema.md) | Definitive column-level database schema: tables, types, nullability, indexes, portability notes |
| [specs/i18n.md](specs/i18n.md) | Localization: Fluent catalogs, locale resolution from the interaction, rules for command code |
| [specs/backup-restore.md](specs/backup-restore.md) | Portable full backup and restore of database, referenced images, and `.env` |
| [specs/implementation-plan.md](specs/implementation-plan.md) | Ordered code-migration plan: phases, command implementation order C0–C17 with their F-fixes, local validation gates |

## Runbooks

- [runbooks/first-data-migration.md](runbooks/first-data-migration.md) — Operator guide for the one-shot legacy data migration: prerequisites, commands per environment (local / Docker / PostgreSQL), report review checklist, re-run rules.

## Conventions

- Specs mark legacy defects explicitly as **BUG** (wrong behavior) or **QUIRK** (surprising but arguably intended). The Rust bot fixes BUGs unless an ADR says otherwise.
- Every nontrivial behavioral claim in a spec cites the JS source (`file.js:line`).
- New design decisions go to `adr/` before implementation.
