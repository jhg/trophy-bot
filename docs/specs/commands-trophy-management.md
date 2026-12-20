# Trophy management commands

Historical behavior from `TrophyBot-Copy/commands/manage/` and `globals.js`.
All seven commands default to Discord's Manage Guild permission. Node's
custom `imsafe` gate also applies where a command declares legacy permissions.
Current Rust behavior is documented below.

## Node behavior (historical)

| Command | Node behavior and material defects |
|---|---|
| `/create` | Creates a per-guild numeric trophy ID. Name ≤32, description ≤128, emoji ≤64, details ≤300, value ±999,999, and at most 150 trophies per guild. PNG/JPEG/GIF image limit is 1 MB. The DB write precedes image validation, so a failed image leaves a trophy behind; duplicate names and fractional values are accepted (`create.js`). |
| `/edit` | Changes name, description, emoji, dedication, details or image; value and signed state cannot change. The image check is ineffective and the expiring CDN URL may be stored instead of a local file (`edit.js`). |
| `/delete` | Immediately removes the trophy, sweeps all users' award arrays and unlinks its image. No confirmation or reward-role recalculation; it may attempt to unlink `images/null` (`delete.js`, `globals.js:252-265`). |
| `/award` | Adds 1–50 copies to a user's award array and stored score. A count below 1 is coerced to 1; the awarder is not recorded (`award.js`). |
| `/revoke` | Intended to remove selected copies, but `Array.pop(id)` ignores the ID and removes the last award, which may belong to a different trophy. The stored score is decremented for the requested trophy and can drift (`revoke.js`). |
| `/clear` | Clears a user's awards and stored score; reward roles are not reliably updated (`clear.js`). |
| `/details` | Displays private trophy details publicly despite its management permission (`details.js`, `events/command.js:14`). |

`getTrophy` first checks a raw numeric key, then chooses the first trophy whose
normalized name contains the input. Empty normalized input can match anything;
raw path-like IDs can traverse quick.db paths (`globals.js:121-147`). Node's
`doRewardRoles` uses an outdated permission flag and usually stops silently;
in Administrator guilds it can run, so imported roles may have been applied
there (`globals.js:169-235`).

## Rust behavior

The seven commands default to Administrator and can be delegated separately
through Discord Integrations. Each command's subcommands share its setting;
the bot has no runtime permission gate on these delegable commands.

Trophies are selected by unique normalized name with autocomplete, not by
numeric ID or substring matching. Names, emoji, dedication, description and
details are limited to 50, 100, 50, 4000 and 1000 UTF-16 units. Values range
from -999,999 to 999,999. There is no per-server trophy count limit.
Trophy lists paginate rather than limiting the catalog size.

`/award`, `/revoke`, and `/clear` accept exactly one user or role recipient.
Role awards do not affect user scores or score-based rewards. `/award` and
`/revoke` accept 1–50 copies; revocation removes copies of the selected trophy.
`@everyone` is not a valid recipient.
User score is computed from award rows, not stored separately. `/details` and
`/export` replies are private. `/delete` asks for confirmation before removing
the trophy and its dependent data; its buttons expire after 60 seconds.

Images are stored under `images/<server_id>/<trophy_uuid>.<extension>`. PNG,
JPEG, GIF, WebP and AVIF are accepted up to 26,148,864 bytes. `/edit` stores
local filenames rather than Discord CDN URLs; see the
[import and image layout](migration-import.md).
