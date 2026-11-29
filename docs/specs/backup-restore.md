# Backup and restore

The CLI owns `backup` and `restore`. Backups run while the bot is online and
read a consistent database snapshot. The archive is `tar.zst`: a versioned
`manifest.json`, one JSONL file for each of the seven application tables,
referenced files from `IMAGES_DIR/<server_id>/<filename>` (default root `images/`), and `.env`. SeaORM's `seaql_migrations` is
not exported as data: restore runs migrations to the manifest's schema version,
imports rows, then runs later migrations.

Backup reads only image filenames referenced by trophy rows in the snapshot.
It rejects missing, unreadable or observably changed images. Filesystem writes
from independent processes cannot be made transactional with the database;
the backup makes a best effort and fails when it detects a race. It does not
pause the bot. Unreferenced images are omitted. PostgreSQL uses a repeatable-read,
read-only transaction. SQLite uses a read transaction without changing the
database journal mode; in DELETE mode, writes may wait until the snapshot ends.
If SQLite is already configured for WAL, its own `-wal`/`-shm` files are part
of normal database operation, not files produced by the backup archive.

Restore validates the archive before changing the target, then requires an
empty database unless `--replace` is set. Replacement clears the target and
replaces the image directory, so a failed run can be repeated. Images missing
from the archive do not discard trophies or awards: the restored trophy's
`image` is set to NULL and the omission is reported. Unreferenced archive
images are not copied.

The target database is selected by the current `.env`'s `DATABASE_URL` by
default. The backed-up `.env` is restored with that URL and the current
`IMAGES_DIR` preserved. A flag can use the archived URL and image root;
another can keep the current `.env` in full. The
archive contains credentials and must be stored with appropriate access
controls. Encryption is not part of format version 1.

The manifest records format and schema versions, creation time, source engine,
row counts and image metadata. Version 1 supports the current one-migration
schema. Restore rejects unsupported future formats or schema versions.

## CLI

Run commands from the directory containing `.env` and `images/`:

```sh
./trophy-bot backup ./backup-2026-11-28.tar.zst
./trophy-bot restore ./backup-2026-11-28.tar.zst
./trophy-bot restore ./backup-2026-11-28.tar.zst --replace
```

`restore` without `--replace` requires all application tables and `images/`
to be empty. `--keep-env` preserves the current `.env` entirely.
`--use-backup-database-url` uses and restores the backed-up URL; it conflicts
with `--keep-env`. By default the backed-up `.env` replaces the current one
except for `DATABASE_URL` and `IMAGES_DIR`, which stay pointed at the selected target.

The archive itself is created with owner-only permissions on Unix. Keep it
outside `images/`, especially for restore with `--replace`. Stop the bot for
restore; backup is designed to run while it remains online. The restore is
repeatable with `--replace` if interrupted; the database and filesystem are
not one atomic transaction.
