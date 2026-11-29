# Role-triggered trophies

`/role-trophies add role trophy [mode]`, `list [page]`, and `remove role trophy`
require Manage Server. Up to 200 rules can be configured per server. A role used
as a score reward in `/rewards` cannot be used as a trigger.
Both add commands serialize their checks and inserts per server, including
when separate bot processes use the same database.

The default `once` mode awards one copy per user per rule. `on-reacquire`
awards again when the bot observes the user without the role and later with it.
The first observation with the role counts as an acquisition, including for
existing role holders; no guild-wide member scan is run when a rule is created.
Manual trophy revocation does not reset the rule's history. Removing and
recreating a rule does. A lost role, including leaving the server, does not
revoke a trophy but rearms `on-reacquire` when observed.

The bot requests the privileged Guild Members intent when Discord's application
flags indicate access. Without access, rules remain saved and the bot runs
without automatic awards. Serenity resumes recoverable Gateway sessions in the
running process. A loss and reacquisition that neither the bot nor a resumed
session observed cannot be reconstructed from the current role list.
