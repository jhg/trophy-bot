# Repository Guidelines

## Project

Trophy Bot is a Discord gamification bot: server admins create trophies and
award them to members; leaderboards and score-threshold roles provide rewards.
This repository contains the Rust rewrite (Serenity, Poise, SeaORM). The legacy
Node.js source under `TrophyBot-Copy/` is a behavioral reference, not runtime
code.

## Sources of truth

- Start with `docs/specs/README.md` for the complete command index.
- Use `docs/specs/rust-parity-plan.md` for intended parity, bug fixes, behavior
  changes, and cutover criteria; use the per-area specs for detailed behavior.
- Use `docs/specs/schema.md` for the database schema and `docs/specs/migration-import.md`
  for legacy data conversion. Architecture decisions live under `docs/adr/`.
- Validate legacy claims against `TrophyBot-Copy/` when needed. Spec citations
  to JavaScript files refer to that directory.

## Development rules

- Run `cargo test` after every code change.
- Use the `log` crate in bot code, never `println!` or `eprintln!`. Keep `main`
  minimal and put behavior in focused modules and functions.
- Put every user-facing string through `src/i18n.rs` and the Fluent catalogs in
  `locales/`; do not construct user-facing text with `format!`. See
  `docs/specs/i18n.md`.
- Change the schema only through SeaORM migrations in `src/migrations/` using
  the schema API. Migrations must work on SQLite (development) and PostgreSQL
  (production); do not use raw SQL for schema changes.
- Treat migrations already pushed to a shared branch, or possibly applied to a
  database, as immutable. Check their Git history before editing them; put
  later schema or data changes in a new migration instead. Edit a migration
  only while it is still unpublished and has not been applied outside disposable
  local test databases.
- Keep regular tests independent of git-excluded production snapshots.

## Running and validation

- `cargo run` starts the bot. Set `DISCORD_TOKEN`, `DISCORD_BOT_ID`, and
  `DATABASE_URL` through the environment or `.env`; `TEST_GUILD_ID`, shard
  options, and `--debug` are available for development.
- Normal bot startup applies pending migrations before connecting to Discord
  and exits if the required schema is still incomplete. `cargo run -- up`
  also applies pending migrations explicitly; `status`, `down`, `fresh`,
  `refresh`, and `reset` are separate subcommands. `fresh` drops all tables;
  check `DATABASE_URL` before running a destructive migration command. The
  URL scheme selects `sqlite://` or `postgres://`.
- `SHARD_START` and `SHARD_END` select the local shard range. In Serenity
  0.12.5, `SHARD_END` is inclusive; defaults `0` through `3` start all four
  shards declared by `SHARD_TOTAL=4`.
- `cargo run -- import --legacy-db ./json.sqlite --images-dir ./legacy-images`
  imports the legacy snapshot into an empty target database. Review its report
  and the migration runbook. `scripts/verify_import.py` takes explicit paths
  for the legacy SQLite, target SQLite, images and report.
- `cargo run -- smoke` exercises the test-guild flow with Discord and a
  disposable database; it requires the legacy snapshot and test credentials.
- `cargo run -- backup <file.tar.zst>` creates a portable full backup while the
  bot runs. `cargo run -- restore <file.tar.zst> --replace` restores it into the
  configured database after stopping the bot. See `docs/specs/backup-restore.md`.
- `cargo test` runs all tests using embedded fixtures or in-memory databases;
  it does not require excluded production snapshots.

## Git-excluded data

`json.sqlite` is the read-only quick.db snapshot used by the importer;
`bot_db.json` and `guilds_db.json` are inspection exports. `legacy-images/`
holds flat Node.js images for the importer; `images/` holds runtime files under
`<server_id>/<filename>`. These files are not in Git. Regular `cargo test`
must not depend on them.
