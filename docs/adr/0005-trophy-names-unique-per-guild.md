# ADR 0005: Unique trophy names per guild

**Status:** Accepted

## Decision

Trophies have internal UUIDv7 IDs; commands select them by name. The database
requires `UNIQUE(guild_id, normalized_name)`. Normalization keeps Unicode
alphanumeric characters and then lowercases them. If that produces an empty
key (for an emoji-only name), it uses the lowercased original. Autocomplete
shows and sends the name; command execution resolves it exactly within the guild.

The importer renames colliding legacy trophies by appending their old numeric
ID, truncating the base to fit 32 characters and adding further disambiguators
if needed. It records every rename. This replaces Node's ambiguous first
substring match while preserving non-Latin and emoji names.
