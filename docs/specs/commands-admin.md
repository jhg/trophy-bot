# Legacy Node administration commands

Historical behavior from `TrophyBot-Copy/commands/manage/` and `globals.js`.
See [Rust behavior](rust-parity-plan.md) for current fixes.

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

`/panel create [kind]` stores one public leaderboard per guild. `kind` selects
`users` (default) or `roles`; both use the same event-driven refresh and
reconciliation path. Refresh signals target the changed board type, and
simultaneous user and role changes are coalesced. Existing and imported panels
remain user panels. Deleting a trophy refreshes panels whose scores changed.

Legacy setting defaults are `dedication_display=2`, `stack_roles=1`,
`hide_unused_trophies=1`, `hide_quit_users=0`, and `leaderboard_format=0`.
The Rust schema keeps these defaults; see [schema](schema.md).
