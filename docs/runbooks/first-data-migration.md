# Runbook: first-time data migration (legacy quick.db → new bot)

Operator guide for running the one-shot data migration. The algorithm and historical 2025 snapshot counts live in [../specs/migration-import.md](../specs/migration-import.md); those counts are not acceptance thresholds for a newer snapshot. Works identically for a local dry-run (SQLite) and the production cutover (PostgreSQL) — only `DATABASE_URL` changes.

## Prerequisites

1. **The legacy snapshot**: `json.sqlite` (the quick.db file from the Node.js bot) in the working directory. Take it from the STOPPED legacy bot for the real migration — a live file can be mid-write.
2. **The legacy images**: copy the flat `images/` directory from the Node.js bot to `./legacy-images/`, or pass its existing path with `--images-dir`. The importer copies referenced files into `IMAGES_DIR/<server_id>/` and stores those relative paths in the target DB. Missing files are reported.
3. **`.env`** with `DATABASE_URL` pointing at the TARGET database and `IMAGES_DIR` pointing at the new image root (plus `DISCORD_TOKEN`/`DISCORD_BOT_ID` if you'll start the bot afterwards).
4. An **EMPTY target database**. The importer refuses to run into a non-empty target (it never merges). First time = apply the schema fresh.

`json.sqlite`, `bot_db.json`, `guilds_db.json`, `legacy-images/`, and `images/` are git-excluded data. They exist only where the migration runs.

## Steps (local binary)

```bash
# 1. Backup the source (never touched, but belt and braces)
cp json.sqlite json.sqlite.backup.$(date +%Y%m%d_%H%M%S)

# 2. Apply the schema to the empty target
cargo run -- fresh          # or `up` on a brand-new database

# 3. Run the import (single transaction; seconds, plus best-effort CDN retries)
cargo run -- import --legacy-db ./json.sqlite --images-dir ./legacy-images --report ./import-report.json

# 4. Deep content verification — must print NO PROBLEMS DETECTED
python3 scripts/verify_import.py --legacy-db ./json.sqlite --target-db ./trophy.sqlite --images-dir ./legacy-images --target-images-dir ./images --report ./import-report.json
```

### Docker variant

`docker-compose.yml` mounts `./json.sqlite` and `./legacy-images/` read-only, plus the new `images/` volume:

```bash
./dev.sh build
./dev.sh migrate    # schema
./dev.sh import     # report persists at ./data/import-report.json
python3 scripts/verify_import.py --legacy-db ./json.sqlite --target-db ./data/trophy.sqlite --images-dir ./legacy-images --target-images-dir ./images --report ./data/import-report.json
```

### PostgreSQL (production cutover)

Same steps with `DATABASE_URL=postgres://user:pass@host/dbname` in the environment. Do a full rehearsal against a scratch Postgres BEFORE the real window (pending by design — see the review's residual risks). The cutover sequence around these steps (announce, stop the Node bot, start the Rust bot, 24 h rollback window) is in migration-import.md's runbook.

## Reviewing the result

The import writes `./import-report.json` and logs the counts measured from the current source. Compare it with the same source using `scripts/verify_import.py`; its `DEEP VERIFICATION: NO PROBLEMS DETECTED` result is the content check. Review the anomaly lists, especially missing local images and failed CDN downloads. The figures below describe a 2025 snapshot, not the required counts for every import:

| Report entry | 2025 snapshot | Meaning / action |
|---|---|---|
| `tombstoned_guilds` | 5 | `/forgetme` deletions — correctly skipped, no action |
| `renamed_trophies` | 643 | duplicate names got their legacy ID suffixed (ADR 0005) — auditable per guild in the JSON |
| `rounded_values` | 44 | float trophy values rounded to integers — listed with before/after |
| `score_mismatches` | 133 (51 `legacy_drift` + 82 `rounding`) | stored legacy scores that were WRONG or float-derived; the recalculated score is correct by definition (ADR 0006) — review, never "fix" |
| `missing_image_files` / `expired_image_urls` | 200 / ≤195 | trophies fall back to no image; review the source filename and each failed CDN URL's `reason` (expiry is only one possible cause) |
| `orphan_disk_files` | 278 | files in `legacy-images/` no trophy references — optional manual cleanup |

If the verifier reports problems, investigate before cutover. Different counts from the historical snapshot alone are not an import failure. To retry after a fix, run `fresh` and re-import (the import is all-or-nothing and repeatable).

## Re-running

The importer is **idempotent by rerun, not by merge**: to repeat it, wipe the target first (`cargo run -- fresh` — this DESTROYS the target database). Never point `fresh` at a database holding post-migration live data.
