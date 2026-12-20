# Role-triggered trophies

This page covers automatic trophies awarded to users who gain a role. It is
unrelated to `/award role`, `/revoke role`, `/clear role`, and
`/leaderboard kind:roles`, where a role itself is the trophy recipient.
Role recipients are stored in `role_trophies`; role-trigger rules use
`role_trophy_rules` and `role_trophy_observations`.

`/trophies role` lists trophies awarded directly to that role, and
`/holders` includes roles alongside users. These read `role_trophies` and are
separate from role-trigger automation.

`/role-trophies add role trophy [mode]`, `list [page]`, and `remove role trophy`
default to Administrator and can be delegated per top-level command in Discord
Integrations. Its subcommands share that setting. Up to 200 rules can be
configured per server. A role used as a score reward in `/rewards` cannot be
used as a trigger.
Both add commands serialize their checks and inserts per server, including
when separate bot processes use the same database.

`/trophy-roles add trophy role`, `list`, and `remove` also default to
Administrator and can be delegated in Integrations. Both directions may use
the same role; exact duplicate links are rejected. Trophy-to-role rules allow
up to 200 links per server. A newly
awarded trophy records a permanent role grant. Removing the rule, revoking or
clearing the trophy, or deleting the trophy does not remove an existing grant.
Rules apply to future awards only; adding one does not scan existing recipients.

When applying a trophy-granted role, the bot records a matching role-to-same-
trophy rule as already observed. This prevents a direct reciprocal rule from
awarding the source trophy again. Other trophy rules on that role still run.
Role assignment is idempotent: roles already held are not added again, so
indirect chains stop when they reach roles the member already has.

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
