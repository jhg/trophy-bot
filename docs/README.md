# Documentation

- [Current command index](specs/README.md) and [database schema](specs/schema.md).
- [Import](specs/migration-import.md) and [backup/restore](specs/backup-restore.md) for data operations.
- Current Rust behavior and historical Node references are documented by
  command area under [`specs/`](specs/README.md). [Architecture decisions](adr/README.md)
  record design rationale.
- [Future ideas](future-ideas.md).

Each command spec keeps the relevant Node behavior as historical context and
documents current Rust behavior separately. `core-behaviors.md` is Node-only.
Its `file.js:line` references point into `TrophyBot-Copy/`; they are historical
evidence, not instructions to reproduce known bugs.
