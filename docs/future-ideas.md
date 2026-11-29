# Future ideas

## Resume Gateway sessions across process restarts

Serenity already resumes shard sessions after recoverable connection drops
within one process. A process restart loses the in-memory session ID, sequence
number, and resume URL; normal shutdown also closes the shards. Consider
persisting and restoring per-shard session state only if recovering events
across restarts becomes necessary. This would require careful integration with
Serenity and handling expired sessions and sensitive session data.

This is outside the planned role-to-trophy automation. That feature relies on
the Gateway's existing in-process resume and documented observed-role state.
