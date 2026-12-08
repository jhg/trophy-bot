# Command index

The Rust bot registers these 27 top-level slash commands:

| Area | Commands | Legacy behavior reference |
|---|---|---|
| Utility | `/about`, `/forgetme`, `/help`, `/imsafe`, `/invite`, `/ping`, `/stats`, `/suggest`, `/support` | [Utility spec](commands-utility.md) |
| Trophy management | `/create`, `/edit`, `/delete`, `/award`, `/revoke`, `/clear`, `/details` | [Management spec](commands-trophy-management.md) |
| User | `/leaderboard`, `/show`, `/trophies`, `/holders` | [User spec](commands-user.md) |
| Server administration | `/export`, `/panel`, `/permissions`, `/rewards`, `/role-trophies`, `/trophy-roles`, `/settings` | [Admin spec](commands-admin.md) |

`/holders`, `/role-trophies`, and `/trophy-roles` are new in Rust. `/imsafe` and `/permissions` remain as compatibility
notices; the old custom permission system is retired. Node's `/language` and
`/trophystats` were never functional and are absent. `/award`, `/revoke`, and
`/clear` also accept roles, and `/leaderboard` can rank roles; these role
recipients are new in Rust.

The role automation commands are described in [Role-triggered trophies](role-trophies.md).

The linked command specs and [core behavior spec](core-behaviors.md) describe
**Node behavior**, including its bugs. See [Rust behavior changes](rust-parity-plan.md)
for the current implementation. [Legacy data](data-model-legacy.md),
[import](migration-import.md), [schema](schema.md), [localization](i18n.md), and
[backup/restore](backup-restore.md) cover data and operations.
