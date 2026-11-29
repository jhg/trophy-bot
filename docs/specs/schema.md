# Database schema

The seven application tables are defined by SeaORM migrations in `src/migrations/`.
SQLite and PostgreSQL share the schema. UUIDv7 IDs and timestamps are generated
by the application; guild deletion cascades to its child rows. User score is
computed from awards, not stored. See [ADRs](../adr/README.md).

## guilds

| Column | Type | Constraints | Notes |
|---|---|---|---|
| id | i64 | PK | Discord snowflake |
| is_safe | bool | NOT NULL default false | legacy `imsafe`; absent in legacy → false |
| created_at / updated_at | timestamp | NOT NULL | |

## trophies

| Column | Type | Constraints | Notes |
|---|---|---|---|
| id | UUID | PK | UUIDv7, app-generated |
| guild_id | i64 | NOT NULL, FK guilds ON DELETE CASCADE | |
| legacy_id | text | NULL | old per-guild string ID ("1".."212"); NULL for post-cutover trophies |
| creator_user_id | i64 | NULL | NULL for the 43 legacy trophies without creator |
| name | varchar(32) | NOT NULL | |
| normalized_name | varchar(64) | NOT NULL | app-maintained: Unicode lowercase, keep alphanumeric of any script; if empty → lowercased raw name (ADR 0005) |
| description | varchar(128) | NOT NULL default text | |
| emoji | varchar(64) | NOT NULL default "🏆" | |
| value | integer | NOT NULL, CHECK −999999..999999 | importer rounds the 44 legacy floats (half-away-from-zero, reported) |
| image | varchar(255) | NULL | `<server_id>/<filename>` under `IMAGES_DIR`; old flat paths remain readable; NULL = no image |
| dedication_user_id | i64 | NULL | |
| dedication_text | varchar(32) | NULL | set for text-only dedications AND alongside user dedications (stored name) |
| details | varchar(300) | NOT NULL default text | |
| signed | bool | NOT NULL default false | |
| created_at / updated_at | timestamp | NOT NULL | created_at = legacy `created` (ms) or synthetic |

Indexes: `UNIQUE(guild_id, normalized_name)` (the ADR 0005 constraint), `(guild_id)`.

## user_trophies — one row per individual award

| Column | Type | Constraints | Notes |
|---|---|---|---|
| id | UUID | PK | UUIDv7 (time-ordered — gives F1 "most recent first" ordering) |
| guild_id | i64 | NOT NULL, FK guilds ON DELETE CASCADE | denormalized on purpose for direct leaderboard queries |
| user_id | i64 | NOT NULL | |
| trophy_id | UUID | NOT NULL, FK trophies ON DELETE CASCADE | |
| awarded_by | i64 | **NULL** | NULL for all imported legacy rows (never tracked); set for new awards (F9) |
| awarded_at | timestamp | NOT NULL | synthetic for imports |
| created_at / updated_at | timestamp | NOT NULL | |

**NO** unique constraint on `(user_id, trophy_id)` — duplicates are required functionality (ADR 0002).
Indexes: `(guild_id, user_id)` (user collections, scores), `(trophy_id)` (cascade, unused-trophy checks), `(guild_id, user_id, trophy_id, awarded_at)` (F1 revoke path).

Score is always `SELECT COALESCE(SUM(t.value),0) FROM user_trophies ut JOIN trophies t ON t.id = ut.trophy_id WHERE ut.guild_id = ? AND ut.user_id = ?`; leaderboard is the same grouped by `user_id` (ADR 0006).

## guild_settings — one row per guild, typed nullable columns

| Column | Type | Constraints | Notes |
|---|---|---|---|
| guild_id | i64 | PK, FK guilds ON DELETE CASCADE | |
| dedication_display | smallint | NULL, CHECK 0..2 | NULL = default 2 |
| stack_roles | smallint | NULL, CHECK 0..1 | NULL = default 1 |
| hide_unused_trophies | smallint | NULL, CHECK 0..1 | NULL = default 1 |
| hide_quit_users | smallint | NULL, CHECK 0..1 | NULL = default 0 |
| leaderboard_format | smallint | NULL, CHECK 0..3 | NULL = default 0 |
| created_at / updated_at | timestamp | NOT NULL | |

NULL = "not explicitly set" → code-side default, mirroring legacy `getSetting` semantics (importer stores only keys present in legacy). Typed columns chosen over key/value rows: 5 fixed settings, compile-time checked.

## role_rewards

| Column | Type | Constraints | Notes |
|---|---|---|---|
| id | UUID | PK | UUIDv7 |
| guild_id | i64 | NOT NULL, FK guilds ON DELETE CASCADE | |
| role_id | i64 | NOT NULL | kept even if the Discord role is deleted (F24: removable without cache) |
| requirement | integer | NOT NULL, CHECK ≥ 1 | |
| created_at / updated_at | timestamp | NOT NULL | |

Indexes: `UNIQUE(guild_id, role_id)` (F22; importer dedupes the 7 legacy duplicate-role guilds keeping the lowest requirement). App-level rules (not DB constraints): max 20 per guild (F23), duplicate `requirement` rejected on add (legacy parity).

## leaderboard_panels

| Column | Type | Constraints | Notes |
|---|---|---|---|
| guild_id | i64 | PK, FK guilds ON DELETE CASCADE | one panel per guild, enforced by PK (F30) |
| channel_id | i64 | NOT NULL | |
| message_id | i64 | NOT NULL | |
| created_at / updated_at | timestamp | NOT NULL | updated_at doubles as "last successful render" for the F32 reconciliation sweep |

## bot_stats — key/value counters

| Column | Type | Constraints | Notes |
|---|---|---|---|
| id | integer | PK auto-increment | (existing table shape) |
| name | varchar | NOT NULL UNIQUE | e.g. `award`, `total`, `trophiesAwarded` (historical), `rootTrophies` (historical) |
| total | i64 | NOT NULL default 0 | new counters count successful executions only (§2 parity) |
| created_at / updated_at | timestamp | NOT NULL | |

Legacy counters are imported once as historical record and never used for validation.

## Portability notes (ADR 0003)

- UUID: native `uuid` in PostgreSQL; BLOB/TEXT in SQLite — SeaORM abstracts; tests must not compare raw storage.
- Timestamps app-generated (`updated_at` set by application code, not triggers).
- `CHECK` constraints expressed via SeaORM schema API; where unsupported, enforced app-side and documented here.
- No `SERIAL`, no `plpgsql`, no partial indexes.
