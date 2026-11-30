# Import legacy data

`import` reads Node's quick.db SQLite file and flat image directory into the
configured SeaORM database and `IMAGES_DIR` (default `./images`). The source is
never modified. Run `up` first; import requires an empty target and never
merges data.

```sh
./trophy-bot up
./trophy-bot import --legacy-db ./json.sqlite --images-dir ./legacy-images --report ./import-report.json
```

The importer skips `-1` guild tombstones, converts valid guilds and trophies,
and preserves each award copy as a separate row. Trophy IDs become UUIDv7;
legacy IDs remain in `trophies.legacy_id`. Duplicate names are made unique per
guild, fractional values are rounded, and missing fields receive defaults.
Reward roles are deduplicated by role ID, keeping the lowest requirement.
Legacy panel targets and explicit settings are carried over. Stored legacy
scores are compared with scores recomputed from awards; differences are
reported, not copied into a score column.

Referenced local images are copied to `IMAGES_DIR/<server_id>/<uuid>.<ext>`;
query suffixes in old filenames are removed from the new name. CDN image URLs
are downloaded on a best-effort basis. Missing files and failed downloads
produce a NULL image reference and a report entry. Unreferenced source files
are listed but not copied. Image work finishes before the database transaction;
the table inserts then commit together.

Review `import-report.json` for tombstones, invalid values, renames, rounding,
missing or failed images, deduplicated rewards, and score differences. The
`expected` column in the log is a **historical snapshot**, not a correctness
check for a newer source. Compare the report to the source actually imported.

For a SQLite target, verify fields and relations independently:

```sh
python3 scripts/verify_import.py \
  --legacy-db ./json.sqlite --target-db ./trophy.sqlite \
  --images-dir ./legacy-images --target-images-dir ./images \
  --report ./import-report.json
```

The verifier only supports SQLite targets. Rehearse a PostgreSQL import
separately before production migration. Keep a backup of the source and run
the Discord smoke flow before retiring the Node bot.
