# Server administration commands

Historical behavior from `TrophyBot-Copy/commands/manage/` and `globals.js`.
Current Rust behavior is documented in the section below.

## Node behavior (historical)

| Command | Node behavior and material defects |
|---|---|
| `/export` | Administrator-only; sends the raw guild JSON as a public attachment despite the intended private reply. Uses a temporary filename shared by concurrent exports (`export.js`). |
| `/panel create/delete` | Stores one channel/message pair per guild. Refresh starts after 60 seconds and waits one second per guild, so a full sweep can take a long time. Creating another panel orphans the old message; delete removes only the DB reference (`panel.js`, `globals.js:602-696`). |
| `/permissions add/list/remove` | Every subcommand only returns a deprecation notice; the old permission-changing code is unreachable (`perms.js`). |
| `/rewards add/remove/clear/list` | Threshold role rules are sorted by requirement. The add limit permits 21 despite a documented limit of 20; duplicate role IDs can be added. A deleted role cannot be selected for removal. Hierarchy checks are broken. Role application usually aborts under discord.js v14, except when the bot has Administrator (`rewards.js`, `globals.js:169-235`). |
| `/settings set/list` | Five settings stored as numeric choices. Set accepts a 1-based number or a first-matching substring; omitted value resets to the default. An unknown setting ID can crash if sent outside Discord's normal choices (`settings.js`, `globals.js:52-103`). |

The Rust-only `/role-trophies` and `/trophy-roles` commands are documented in
[Role-triggered trophies](role-trophies.md).

## Rust behavior

`/panel`, `/rewards`, `/role-trophies`, `/trophy-roles`, and `/settings` default
to Administrator. Discord Integrations can delegate each top-level command;
its subcommands share that command's setting. The bot does not apply an
additional runtime permission gate to these commands. `/export` remains
Administrator-only in both its Discord default and runtime check. See the
per-command policy in this section and the user and utility command specs.

`/panel create [kind]` stores one public leaderboard per guild. `kind` selects
`users` (default) or `roles`; both use the same event-driven refresh and
reconciliation path. Refresh signals target the changed board type, and
simultaneous user and role changes are coalesced. Existing and imported panels
remain user panels. Score changes request a refresh after a five-second
per-guild debounce. A reconciliation sweep starts one minute after startup and
repeats every 15 minutes; inaccessible targets stay recorded, and records are
removed only when Discord confirms their message is gone. Deleting a trophy
refreshes panels whose scores changed.

`/rewards` configures score-threshold roles. `remove` accepts a configured
role's name, mention, or ID, so a deleted role can still be removed. Role
changes are reconciled after user score changes caused by `/award`, `/revoke`,
and `/clear`; changing the reward rules does not trigger a guild-wide member
scan. Reward roles must be below the actor's highest role (unless the actor
owns the server) and below the bot's highest role when assigned.

`/settings` retains the defaults documented in [schema](schema.md). `/export`
creates a private data export and remains Administrator-only at runtime, even
if Discord Integrations is configured to allow another member or role.
`/permissions` remains a compatibility notice and requires Manage Server; it
does not create bot-managed command overrides.

Legacy setting defaults are `dedication_display=2`, `stack_roles=1`,
`hide_unused_trophies=1`, `hide_quit_users=0`, and `leaderboard_format=0`.
The Rust schema keeps these defaults; see [schema](schema.md).
