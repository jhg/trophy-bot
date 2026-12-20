# User commands

Historical behavior from `TrophyBot-Copy/commands/users/` and `globals.js`.
These commands are public and do not use the legacy `imsafe` gate. The Rust bot
also adds `/holders`; current Rust behavior is documented below.

## Node behavior (historical)

| Command | Node behavior and material defects |
|---|---|
| `/leaderboard [page]` | Sorts stored `trophyValue`, 10 rows per page, with medals for the top three. Zero-score users are hidden. The displayed total sums visible users only; ranks use the raw page even when the page is clamped. Name formats 1–3 can fail when a user has left; membership filtering depends on cache state (`leaderboard.js`, `globals.js:149-167,591-656`). |
| `/show trophy` | Public trophy embed with local image, stored URL or default image. Missing local files can fail the command; some imported CDN URLs expire. Dedication mode “Always Name” can show the stored old name instead of the live one (`show.js`, `globals.js:33-49`). |
| `/trophies user [user] [page]` | Aggregates duplicate awards by trophy and shows the stored total score. Missing trophy IDs are skipped; a failed user lookup may use the invoker's name as fallback (`trophies.js:31-80`). |
| `/trophies guild [page]` | Lists trophies by value, optionally hiding unused ones. Intended manager exemptions are broken, so the setting applies to everyone. The displayed count includes trophies hidden from the list (`trophies.js:85-145`). |

`/trophystats` is an empty file and was never registered. Node's selection of a
trophy uses raw numeric IDs or a first-match substring search
(`globals.js:121-147`); Rust uses unique names and autocomplete.

## Rust behavior

`/show`, `/trophies`, `/holders`, and `/leaderboard` are public by default.
Each can be restricted per server from **Server Settings → Integrations**.

- `/trophies user`, `/trophies role`, and `/trophies guild` show awards to a
  member, a role, or the server's trophy catalog. User and role views group
  duplicates, show the aggregate score and paginate by ten trophies. Role
  awards show their latest award time.
- `/trophies guild` treats a trophy as used when it has at least one user or
  role award. The unused-trophy setting hides it for all viewers only when
  neither recipient type has an award.
- `/holders trophy` reports distinct user and role recipients, their copy
  counts, and separate totals. Pages retain the locale used by the command.
- `/trophies` and `/holders` use public previous/next buttons when the result
  needs multiple pages. `/show` has a public button that opens a separate
  paginated holders view; its buttons preserve the locale used for the original
  command.
- User trophy rows show the latest known award time in the viewer's local
  timezone. Imported awards omit the date because their original time is
  unknown.
- `/leaderboard kind:roles` ranks role recipients by award value, includes
  zero totals and labels deleted roles. It does not use user-only leaderboard
  settings. `/panel create kind:roles` creates a persistent role leaderboard;
  users remain the default.
- `/stats` and the rotating profile activity count individual awards from
  both recipient tables. Trophy definitions remain a separate total.
