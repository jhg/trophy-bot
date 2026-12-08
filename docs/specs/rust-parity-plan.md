# Rust behavior relative to Node

The Rust bot preserves functional Node commands and fixes the defects recorded
in the [legacy command specs](README.md). This file summarizes deliberate
user-visible differences. The source of truth for current behavior is the Rust
code and its tests; the Node specs remain historical evidence.

## Commands and permissions

- `/holders trophy [page]` is new: it lists distinct users and roles holding a
  trophy, with copy counts and separate recipient totals. It uses 10 rows of
  each recipient type per page.
- `/award`, `/revoke`, and `/clear` accept either a user or a role (exactly
  one). `/award role` inserts one row per copy in `role_trophies`;
  `/revoke role` removes the newest copies; `/clear role` removes all role
  awards. Role awards never change user scores, score rewards, or
  trophy-to-role grants. `@everyone` is rejected.
- `/leaderboard kind:roles` ranks roles by `SUM(trophy.value)`, includes
  zero totals, and shows deleted roles as deleted. It needs no member lookups
  and ignores `hide_quit_users` and `leaderboard_format`.
- `/trophies role` lists a role's aggregated awards and score. `/trophies guild`
  counts awards to users and roles when deciding whether a trophy is used.
- `/stats` and the rotating profile activity count both user and role award
  rows. Trophy definitions remain a separate count.
- `/panel create kind:roles` creates a persistent role leaderboard; users remain
  the default. The `leaderboard_panels.kind` migration defaults existing panels
  to users, and refreshes target only the affected board type.
- `/trophies` and `/holders` use public previous/next buttons when needed.
- `/show` has a public button that opens a separate, paginated `/holders` list
  in the original message's locale; the trophy card stays visible.
  Any viewer can navigate; each press reloads the data and keeps the original
  command locale. Public `/trophies guild` pages honor `hide_unused_trophies`
  for every viewer.
- `/trophies user` shows the latest known award time per trophy in each viewer's
  local timezone. Imported awards have no known award time and omit the date.
- Trophy selection uses unique names and autocomplete instead of legacy numeric
  IDs and partial matches ([ADR 0005](../adr/0005-trophy-names-unique-per-guild.md)).
- `/delete` and `/forgetme` require confirmation; their buttons expire after
  60 seconds. `/rewards remove` accepts a role name suggestion, mention, or ID
  so deleted roles remain removable.
- `/imsafe` and `/permissions` remain as compatibility notices. Management
  access uses Discord permissions. `/language` and `/trophystats` were dead
  Node commands and are absent.
- Replies intended as private, including `/details` and `/export`, are
  ephemeral. `/help` describes the current permissions model.

## Data and behavior

- Scores come from award rows, not a stored total ([ADR 0006](../adr/0006-score-computed-on-the-fly.md)).
  `/revoke` removes the requested trophy; legacy score drift is not preserved.
- Role rewards are recalculated after score changes and applied with Discord's
  current role hierarchy rules. Deleted roles can be removed from the rules.
- Panels refresh after score changes and during reconciliation. Inaccessible
  targets remain recorded; a panel is removed only when Discord confirms that
  its message is gone.
- New images use `images/<server_id>/<filename>` and accept PNG, JPEG, GIF,
  WebP, and AVIF up to 26,148,864 bytes. The import moves legacy flat images
  into this layout ([import](migration-import.md)). `/create` has no per-guild
  trophy count limit; list views remain paginated.
- Trophy names, emoji, dedications, descriptions, and details allow 50, 100,
  50, 4000, and 1000 UTF-16 units respectively. `/edit` reports description
  changes without repeating the full old and new text.
- A global English `Watching` activity rotates through eight messages every
  60 seconds after a 10-second startup delay; its text and order live in
  `src/bot/profile_activity.rs` ([ADR 0011](../adr/0011-rotating-profile-activity.md)).
- The support-server welcome role belongs to that server's administration,
  outside this bot.

## Validation before a production migration

1. Apply migrations and import into the intended SQLite or PostgreSQL target;
   review the import report against **that source snapshot**. Historical
   counts in old specs are not an acceptance threshold.
2. For SQLite, run `scripts/verify_import.py` with explicit source, target,
   image, and report paths ([import instructions](migration-import.md)).
3. Run `cargo test` and the Discord smoke flow on a test guild. Keep a rollback
   copy of the source data and the Node bot until the migration is accepted.
