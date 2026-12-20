# Database schema

The twelve application tables are defined by SeaORM migrations in `src/migrations/`.
Normal startup applies pending migrations before connecting to Discord.

SQLite and PostgreSQL share the data model. UUIDv7 IDs and timestamps are generated
by the application; guild deletion cascades to its child rows. User score is
computed from awards, not stored. See [ADRs](../adr/README.md).
SQLite retains the original `VARCHAR` declarations because it does not enforce
their lengths; the bot applies the current limits on both databases.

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
| legacy_id | text | NULL | old per-guild string ID; NULL for new trophies |
| creator_user_id | i64 | NULL | may be absent in legacy data |
| name | varchar(50) on PostgreSQL | NOT NULL | |
| normalized_name | varchar(150) on PostgreSQL | NOT NULL | app-maintained: Unicode lowercase, keep alphanumeric of any script; if empty → lowercased raw name (ADR 0005) |
| description | varchar(4000) on PostgreSQL; historical varchar(128) declaration on SQLite | NOT NULL default text | SQLite does not enforce the declared length; the bot limits descriptions to 4000 UTF-16 units for Discord embeds |
| emoji | varchar(100) on PostgreSQL | NOT NULL default "🏆" | |
| value | integer | NOT NULL, CHECK −999999..999999 | importer rounds legacy floats and reports them |
| image | varchar(255) | NULL | `<server_id>/<filename>` under `IMAGES_DIR`; old flat paths remain readable; NULL = no image |
| dedication_user_id | i64 | NULL | |
| dedication_text | varchar(50) on PostgreSQL | NULL | set for text-only dedications AND alongside user dedications (stored name) |
| details | varchar(1000) on PostgreSQL | NOT NULL default text | |
| signed | bool | NOT NULL default false | |
| created_at / updated_at | timestamp | NOT NULL | created_at = legacy `created` (ms) or synthetic |

Indexes: `UNIQUE(guild_id, normalized_name)` (the ADR 0005 constraint), `(guild_id)`.

## user_trophies — one row per individual award

| Column | Type | Constraints | Notes |
|---|---|---|---|
| id | UUID | PK | UUIDv7 |
| guild_id | i64 | NOT NULL, FK guilds ON DELETE CASCADE | denormalized on purpose for direct leaderboard queries |
| user_id | i64 | NOT NULL | |
| trophy_id | UUID | NOT NULL, FK trophies ON DELETE CASCADE | |
| awarded_by | i64 | NULL | NULL for imports and automatic awards; set for manual awards |
| awarded_at | timestamp | NOT NULL | synthetic for imports |
| awarded_at_known | bool | NOT NULL default false | false for imports and existing automatic awards without reliable provenance; true for dated awards |
| created_at / updated_at | timestamp | NOT NULL | |

There is no unique constraint on `(user_id, trophy_id)`: duplicate awards are
valid. Indexes: `(guild_id, user_id)`, `(trophy_id)`, and
`(guild_id, user_id, trophy_id, awarded_at)`.

Score is always `SELECT COALESCE(SUM(t.value),0) FROM user_trophies ut JOIN trophies t ON t.id = ut.trophy_id WHERE ut.guild_id = ? AND ut.user_id = ?`; leaderboard is the same grouped by `user_id` (ADR 0006).

## role_trophies — one row per individual award to a role

| Column | Type | Constraints | Notes |
|---|---|---|---|
| id | UUID | PK | UUIDv7 |
| guild_id | i64 | NOT NULL, FK guilds ON DELETE CASCADE | denormalized for direct role leaderboard queries |
| role_id | i64 | NOT NULL | kept even if the Discord role is deleted |
| trophy_id | UUID | NOT NULL, FK trophies ON DELETE CASCADE | |
| awarded_by | i64 | NULL | set for manual `/award role` |
| awarded_at | timestamp | NOT NULL | |
| created_at / updated_at | timestamp | NOT NULL | |

There is no unique constraint on `(guild_id, role_id, trophy_id)`: duplicate
awards are valid. Indexes: `(guild_id, role_id)`, `(trophy_id)`, and
`(guild_id, role_id, trophy_id, awarded_at)`.

Role awards never affect user scores, user leaderboards, score rewards, or
trophy-to-role grants. The role leaderboard is
`SELECT COALESCE(SUM(t.value),0) FROM role_trophies rt JOIN trophies t ON t.id = rt.trophy_id WHERE rt.guild_id = ? GROUP BY rt.role_id`,
including roles whose total is 0. Ties order by ascending `role_id`.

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

NULL means the setting was not explicitly set; code supplies the default.

## role_rewards

| Column | Type | Constraints | Notes |
|---|---|---|---|
| id | UUID | PK | UUIDv7 |
| guild_id | i64 | NOT NULL, FK guilds ON DELETE CASCADE | |
| role_id | i64 | NOT NULL | kept even if the Discord role is deleted |
| requirement | integer | NOT NULL, CHECK ≥ 1 | |
| created_at / updated_at | timestamp | NOT NULL | |

Index: `UNIQUE(guild_id, role_id)`. The importer deduplicates old role IDs;
the app limits new rewards to 20 per guild and rejects duplicate requirements.

## role_trophy_rules and role_trophy_observations

`role_trophy_rules` links a server role to a trophy and stores whether awards
repeat after an observed loss and reacquisition. `(guild_id, role_id,
trophy_id)` is unique. `role_trophy_observations` stores the last observed role
state, whether it was ever awarded, and whether its current presence came from
a trophy-granted role for each `(rule_id, user_id)` primary key.
Both tables cascade when their parent rule, trophy, or guild is deleted.

## trophy_role_rules and trophy_role_grants

`trophy_role_rules` links trophies to roles, with unique
`(guild_id, trophy_id, role_id)` links and indexes for both lookup directions.
`trophy_role_grants` records permanent role entitlements per
`(guild_id, user_id, role_id, trophy_id)`. It deliberately has no trophy
foreign key: revoking or deleting a trophy, or removing its rule, must not
remove roles already granted. Both tables cascade with guild deletion.

## leaderboard_panels

| Column | Type | Constraints | Notes |
|---|---|---|---|
| guild_id | i64 | PK, FK guilds ON DELETE CASCADE | one panel per guild |
| channel_id | i64 | NOT NULL | |
| message_id | i64 | NOT NULL | |
| kind | text | NOT NULL default `users` | `users` or `roles`; additive migration preserves existing panels as user boards |
| created_at / updated_at | timestamp | NOT NULL | updated_at records the last successful render |

## bot_stats — key/value counters

| Column | Type | Constraints | Notes |
|---|---|---|---|
| id | integer | PK auto-increment | (existing table shape) |
| name | varchar | NOT NULL UNIQUE | e.g. `award`, `total`, `trophiesAwarded` (historical), `rootTrophies` (historical) |
| total | i64 | NOT NULL default 0 | new counters count successful executions |
| created_at / updated_at | timestamp | NOT NULL | |

Legacy counters are imported once as historical record and never used for validation.

## Portability notes (ADR 0003)

- UUID: native `uuid` in PostgreSQL; BLOB/TEXT in SQLite — SeaORM abstracts; tests must not compare raw storage.
- Timestamps app-generated (`updated_at` set by application code, not triggers).
- `CHECK` constraints expressed via SeaORM schema API; where unsupported, enforced app-side and documented here.
- No `SERIAL`, no `plpgsql`, no partial indexes.
