# Utility commands

Historical behavior from `TrophyBot-Copy/commands/bot/`. The Rust bot's current
commands are indexed in [README.md](README.md).

## Node behavior (historical)

| Command | Node behavior that matters for parity |
|---|---|
| `/about` | Static information and links (`about.js`). |
| `/forgetme` | Owner confirms with a button; image files are unlinked, the guild value becomes `-1`, then the bot leaves. No cancel button is rendered and unlink failures are swallowed (`forgetme.js`, `events/button.js`, `globals.js:367-385`). |
| `/help` | Static guide teaching the now retired custom permissions (`help.js`). |
| `/imsafe` | Sets a one-way guild flag; only commands declaring legacy `permissions` are gated. New guilds start safe (`imsafe.js`, `events/command.js:39-44`). |
| `/invite` | Static OAuth2 link; intended private reply is public because dispatch deferred publicly (`invite.js`, `events/command.js:14`). |
| `/ping` | Reports gateway ping and interaction-to-defer elapsed time, not an HTTP round trip (`ping.js`). |
| `/stats` | Historical counters, cache sizes and uptime; its declared cooldown is never enforced (`stats.js`, `events/command.js`). |
| `/suggest` | Sends users to the support server; declared cooldown is never enforced (`suggest.js`). |
| `/support` | Static support and issue links; intended private reply is public (`support.js`). |

`/language` was fully commented out and never registered. Node increments
command counters before execution, including failed commands
(`events/command.js:46-49`). Current Rust behavior is documented below.

## Rust behavior

`/stats` uses live database counts for guilds, trophy definitions, and
all individual awards to users and roles. Cache sizes, uptime, registered
commands, and successful command runs are reported separately.

`/forgetme` requires Administrator and the exact server owner. After
confirmation it deletes all stored guild data, removes its image files on a
best-effort basis, and leaves the server. Its confirmation expires after 60
seconds; the owner is checked again when the button is pressed.

## Rust authorization

`/about`, `/help`, `/invite`, `/ping`, `/stats`, `/suggest`, and `/support` are
public by default and can be restricted per server in Discord Integrations.
`/forgetme` requires Administrator and the exact server owner; the owner check
is repeated when its confirmation button is pressed. `/imsafe` remains a
Manage Server compatibility notice. See the
permission defaults in the command specs for trophy management and server
administration.
