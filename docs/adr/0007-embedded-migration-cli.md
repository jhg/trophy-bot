# ADR 0007: Migrations in the bot CLI

**Status:** Accepted

The binary runs SeaORM migrations through `up`, `down`, `status`, `fresh`,
`refresh`, and `reset`. This avoids a separate migration executable at deploy
time. Migrations change schema only; the legacy importer is a separate command
([ADR 0008](0008-legacy-import-as-cli-subcommand.md)). The same migrations run
on SQLite and PostgreSQL.
