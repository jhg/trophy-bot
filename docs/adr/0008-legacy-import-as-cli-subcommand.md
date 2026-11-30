# ADR 0008: Separate legacy import

**Status:** Accepted

Schema migrations must not read production files. After `trophy-bot up`, run
`trophy-bot import --legacy-db ./json.sqlite --images-dir ./legacy-images`
against an empty target. The importer converts the quick.db JSON blobs in one
database transaction and writes a report of anomalies. See the
[import instructions](../specs/migration-import.md) for image handling and
validation.
