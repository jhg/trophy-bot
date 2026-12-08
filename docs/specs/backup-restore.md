# Backup and restore

`backup` creates a portable `.tar.zst` archive containing a versioned manifest,
JSONL rows for the twelve bot tables, referenced files from
`IMAGES_DIR/<server_id>/<filename>`, and `.env`. Restore runs the required
SeaORM migrations before importing rows; it does not import
`seaql_migrations` as data. The archive contains credentials, so restrict
access to it.

The manifest records the schema migration version. Older archives without
role awards remain restorable; panels from before panel kinds default to user
leaderboards. Guild JSON exports are separately versioned and include the
panel kind.

```sh
./trophy-bot backup ./backup.tar.zst
./trophy-bot restore ./backup.tar.zst
./trophy-bot restore ./backup.tar.zst --replace
```

Backup can run while the bot is online. It reads a consistent database snapshot
and includes only images referenced there. A missing, unreadable, or observably
changed image aborts backup. Filesystem changes by other processes cannot be
made atomic with the database; detected races fail the run. The backup leaves
no temporary snapshot files.

Stop the bot before restore. Restore validates the archive before changing the
target, then requires empty bot tables and `images/` unless `--replace` is set.
`--replace` clears both so an interrupted restore can be retried. Unreferenced
images are skipped; a trophy whose image is missing from the archive is
restored with `image = NULL`. Database and filesystem changes are not one
atomic transaction.

By default, restore uses the current `DATABASE_URL` and `IMAGES_DIR`, while
replacing other `.env` values from the archive. `--keep-env` preserves the
current `.env` entirely. `--use-backup-database-url` selects the archived
`DATABASE_URL` and image root; it conflicts with `--keep-env`. Keep the archive
outside the image directory, especially when using `--replace`.
