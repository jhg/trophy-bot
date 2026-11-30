# Legacy Node trophy management

Historical behavior from `TrophyBot-Copy/commands/manage/` and `globals.js`.
All seven commands default to Discord's Manage Guild permission. Node's
custom `imsafe` gate also applies where a command declares legacy permissions.
See [Rust behavior](rust-parity-plan.md) for the fixes.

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
