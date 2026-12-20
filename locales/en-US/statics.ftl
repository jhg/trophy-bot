# Static utility commands — en-US catalog (batch: help/invite/support/suggest/
# imsafe/permissions). Keys are prefixed with the command name to stay
# globally unique. Note: Fluent continuation lines must not start with
# "*", "[" or "." — hence the leading bullets/emoji before markdown.

help-title = How to trophies 101
help-description =
    Create custom trophies, award them to members and climb the leaderboard!

    🏆 **Trophy management** (Administrator by default; configurable per command in Integrations)
    • `/create` — create a new trophy for your server
    • `/edit` — edit an existing trophy
    • `/delete` — delete a trophy
    • `/award` — award a trophy to a member
    • `/revoke` — take an awarded trophy back
    • `/clear` — reset a member's trophies and score
    • `/details` — view a trophy's private details

    👥 **For everyone**
    • `/show` — showcase a trophy
    • `/holders` — list the members who hold a trophy
    • `/trophies user | guild` — list a member's or the server's trophies
    • `/leaderboard` — ranking of members by score

    ⚙️ **Server setup** (Administrator by default; configurable per command in Integrations)
    • `/settings` — configure the bot for this server
    • `/rewards` — automatic role rewards based on score
    • `/role-trophies` — automatically award trophies based on member roles
    • `/trophy-roles` — automatically grant roles when trophies are awarded
    • `/panel` — auto-updating leaderboard panel
    • `/export` — export your server's data (Administrator only; cannot be delegated)
    • `/forgetme` — delete all server data (server owner only; cannot be delegated)

    Public commands are available to everyone by default. Server administrators can allow or deny each configurable command for roles, members or channels in **Server Settings → Integrations → { $bot_name } Bot**. Subcommands share their parent command's setting.

invite-title = Invite Me to Your Server!
invite-description =
    Want trophies in another server?

    🔗 [Click here to invite { $bot_name } Bot]({ $url })

support-title = ❓ You need support?
support-description =
    Here is how to get help:

    • Join the [Support Server](https://discord.gg/kNmgU44xgU)
    • Report bugs on [GitHub Issues](https://github.com/Aidanete/trophy-bot/issues)
    • Have an idea? Use `/suggest`

suggest-title = 🫂 Migrating Suggestions
suggest-description =
    The in-bot suggestion system was removed in version 1.4.

    Please share your ideas directly in our [Support Server](https://discord.gg/kNmgU44xgU) — we would love to hear them!

imsafe-safe = ✅ You're currently on safe mode :)

permissions-deprecated-title = ⚠️ Caution!
permissions-deprecated-description =
    The custom permission system is **deprecated** and no longer does anything.

    Use Discord's native slash-command permissions instead: open **Server Settings → Integrations → { $bot_name } Bot** to choose which roles, members and channels may use each command.

    Need a hand? Join the [Support Server](https://discord.gg/kNmgU44xgU).
