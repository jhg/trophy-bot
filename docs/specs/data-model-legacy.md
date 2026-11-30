# Legacy quick.db data

Node stores two JSON documents, `bot` and `guilds`, in `json.sqlite`. The
importer reads them without modifying the source. Historical totals below
come from a **2025 snapshot** and are not thresholds for later imports.

| 2025 snapshot | Count |
|---|---:|
| Valid guilds / `-1` tombstones | 2,488 / 5 |
| Trophies / award-array entries | 10,853 / 60,554 |
| Panels / nonempty settings | 461 / 162 |
| Local image references / missing files / CDN URLs | 2,693 / 200 / 195 |
| Duplicate-name trophies / fractional values | 643 / 44 |

`bot` contains `commands.*`, `trophies` and `trophiesAwarded` counters. These
are imported as historical `bot_stats`, not trusted as live totals. Its
`version`, `defaultLanguage`, `bannedUsers`, `lastDay`, and `milestone` fields
are not migrated.

Each `guilds` key is a guild snowflake. A value of `-1` is a `/forgetme`
tombstone and is skipped. A guild object contains `trophies`, `users`,
`rewards`, `settings`, and sometimes `panel` and `imsafe`. Its `id`, `language`,
`restapi`, and deprecated `permissions` fields are ignored. Missing `imsafe`
means false; missing settings use code defaults.

- `trophies` is keyed by per-guild numeric strings plus a `current` counter
  that is **not** a trophy. Some old trophies lack `creator`, `created`,
  `signed`, or `details`; the importer fills defaults. Names can collide and
  values can be fractional. Dedication may be empty, text-only, or a user ID
  with a stored name.
- `image` may be NULL, a flat local filename (sometimes containing a URL query
  suffix), or an expiring Discord CDN URL. Referenced files can be missing;
  unreferenced files also exist. The importer reports both cases.
- `users.<id>.trophies` is an array of trophy-ID strings; duplicates mean
  multiple awards. `trophyValue` is a denormalized total that can drift and is
  used only for the import comparison. Awards are migrated from the arrays,
  including results of Node's incorrect `/revoke` behavior.
- `rewards` holds role ID and integer threshold pairs; some guilds repeat a
  role ID. `panel` stores channel and message IDs. The five setting defaults
  are listed in [schema.md](schema.md).

See [import](migration-import.md) for conversion and validation, and
[legacy commands](README.md) for the bugs that produced these anomalies.
