# Legacy Node core behavior

Historical behavior from `TrophyBot-Copy/index.js`, `events/*.js` and
`globals.js`. Current behavior is documented in the per-area command specs;
design rationale is recorded in the [ADRs](../adr/README.md).

- Startup loads event and command modules dynamically, opens quick.db's `bot`
  and `guilds` tables, and registers commands globally; debug mode registers
  them in test guilds (`index.js`, `events/ready.js`, `globals.js:290-365`).
- Every guild command is deferred **publicly**. The dispatcher creates the
  guild record on first use, checks the `imsafe` flag only for modules declaring
  legacy permissions, increments counters before execution, then runs the
  command (`events/command.js:9-49`). Declared cooldowns are never checked.
- The old admin permission string is invalid under discord.js v14. Some event
  handlers and Discord calls are not awaited; rejected promises can crash the
  process. Error reporting can also fail when its support channel is
  unavailable (`events/command.js`, `globals.js:169-235`).
- Button handling only supports `/forgetme` confirmation; there is no Node
  button pagination. A cancel branch exists but no cancel button is rendered
  (`events/button.js`).
- `getTrophy` accepts a raw numeric key or the first normalized-name substring
  match; `getSetting` returns configured numeric choices or defaults
  (`globals.js:52-147`). `getPage` clamps the page option, but some commands
  calculate ranks from the unclamped input (`globals.js:591-600`).
- `doRewardRoles` depends on a broken permission check. In guilds where the bot
  has Administrator, role updates can still occur; add-before-remove ordering
  can strip duplicate reward roles (`globals.js:169-235`).
- `updatePanels` waits 60 seconds, then visits every guild with a one-second
  delay between them. Deleted channels or messages remain recorded and are
  retried (`globals.js:602-696`).
- `changeActivity` starts after 10 seconds and randomly selects among eight
  `Watching` themes every 60 seconds, including `/invite`. It uses historical
  quick.db counters and cache sizes (`globals.js:449-480`).
- Member cache refresh fetches all members at startup and on a day-of-month
  change; this makes quit-user checks cache-dependent (`globals.js:482-496`).
- `/forgetme` writes a `-1` tombstone rather than deleting the guild key.
  `guildDelete` does not clean data (`globals.js:367-385`, `events/leave.js`).
- A welcome role is assigned only in the support server (`events/user.js`). It
  belongs to that server's administration and is outside Rust bot parity.
