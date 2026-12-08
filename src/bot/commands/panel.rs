//! `/panel create|delete` — the single persistent leaderboard message
//! (batch C13).
//!
//! Spec: docs/specs/commands-admin.md §/panel. Fixes applied:
//! - F30: `create` best-effort deletes the previous panel message after the
//!   replacement was sent (legacy orphaned it forever) — send-new-first so a
//!   failed render/send never destroys a working panel; `delete` also
//!   deletes the Discord message, not just the record.
//! - F31: the DB record is written ONLY after the panel message was
//!   successfully sent — a failed send leaves no record (legacy persisted a
//!   record pointing at a raw "Creating panel..." stub).
//! - The legacy "Creating panel..." two-step is gone: the message is sent
//!   already carrying the rendered leaderboard embed.
//! - QUIRK fix: `delete` with no panel says so instead of claiming success.
//!
//! Deviation from legacy (justified): legacy publicly deferred and then
//! DELETED its own interaction reply on success. The intent — no visible
//! chatter next to the panel — is served cleaner by an ephemeral
//! confirmation, matching the Rust-target style used by `/export`.
//!
//! Panel CONTENT renders with the default locale (`i18n::resolve(None)`),
//! not the invoker's: the background updater has no interaction locale, and
//! the message must not flip language between refreshes. Confirmations use
//! the invoker's locale as usual. Rendering shares `crate::bot::render`
//! with `/leaderboard` or `/leaderboard kind:roles` (page 1, no footer —
//! legacy panels had no footer).
//!
//! Refreshes are event-driven via `crate::bot::panel_updater` (F29/F32).

use poise::serenity_prelude as serenity;

use crate::bot::{Context, Error, panel_updater, render, util};
use crate::i18n;

#[derive(Debug, Clone, Copy, poise::ChoiceParameter)]
enum PanelKind {
    #[name = "Users"]
    Users,
    #[name = "Roles"]
    Roles,
}

impl PanelKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Users => "users",
            Self::Roles => "roles",
        }
    }
}

/// Create a leaderboard panel. You can only have one panel at a time.
#[poise::command(
    slash_command,
    guild_only,
    default_member_permissions = "MANAGE_GUILD",
    required_permissions = "MANAGE_GUILD",
    subcommands("create", "delete"),
    subcommand_required
)]
pub async fn panel(_ctx: Context<'_>) -> Result<(), Error> {
    // Never reached: subcommand_required.
    Ok(())
}

/// Create an auto-updating leaderboard panel in this channel.
#[poise::command(slash_command, guild_only)]
async fn create(
    ctx: Context<'_>,
    #[description = "Which leaderboard to show. Defaults to users"] kind: Option<PanelKind>,
) -> Result<(), Error> {
    let locale = util::locale(&ctx);
    let guild_id = util::require_guild_id(&ctx)?;
    let db = &ctx.data().db;

    // The first render can exceed the 3 s interaction window (member
    // lookups), so acknowledge early; the confirmation stays ephemeral.
    ctx.defer_ephemeral().await?;

    let panel_locale = i18n::resolve(None);
    let kind = kind.unwrap_or(PanelKind::Users);
    let guild_name = ctx
        .guild()
        .map(|guild| guild.name.to_string())
        .unwrap_or_else(|| i18n::t(&panel_locale, "leaderboard-guild-fallback"));
    let embed = match kind {
        PanelKind::Users => {
            render::render_leaderboard(
                db,
                ctx.serenity_context(),
                guild_id,
                &guild_name,
                1,
                &panel_locale,
                false,
            )
            .await?
        }
        PanelKind::Roles => {
            let names = ctx.guild().map(|guild| {
                guild
                    .roles
                    .iter()
                    .map(|(id, role)| (id.get() as i64, role.name.clone()))
                    .collect()
            });
            render::render_role_leaderboard(
                db,
                guild_id.get() as i64,
                names.as_ref(),
                &guild_name,
                1,
                &panel_locale,
                false,
            )
            .await?
        }
    };

    // F31: send first; the record exists only for a message that exists.
    // The new message is sent BEFORE the old panel is touched, so a failed
    // render/send leaves any existing panel fully intact (message + record).
    let message = match ctx
        .channel_id()
        .send_message(
            ctx.serenity_context(),
            serenity::CreateMessage::new().embed(embed),
        )
        .await
    {
        Ok(message) => message,
        Err(error) => {
            log::warn!(
                "/panel create could not send the panel message (guild={}, channel={}): {error}",
                guild_id.get(),
                ctx.channel_id().get()
            );
            return util::reply_error(ctx, i18n::t(&locale, "panel-create-failed"), true).await;
        }
    };

    // F30: replace semantics — drop the previous panel message (best
    // effort, logged inside) so it is not orphaned in its channel. Done
    // only after the replacement exists.
    if let Some(old) = panel_updater::get_panel(db, guild_id.get() as i64).await? {
        panel_updater::delete_panel_message(ctx.serenity_context(), &old).await;
    }

    panel_updater::save_panel_kind(
        db,
        guild_id.get() as i64,
        ctx.channel_id().get() as i64,
        message.id.get() as i64,
        kind.as_str(),
    )
    .await?;

    let embed = serenity::CreateEmbed::new()
        .colour(util::COLOR_SUCCESS)
        .description(i18n::t(&locale, "panel-created"));
    util::reply_embed(ctx, embed, true).await
}

/// Delete the panel for the leaderboard.
#[poise::command(slash_command, guild_only)]
async fn delete(ctx: Context<'_>) -> Result<(), Error> {
    let locale = util::locale(&ctx);
    let guild_id = util::require_guild_id(&ctx)?;
    let db = &ctx.data().db;

    let Some(panel) = panel_updater::get_panel(db, guild_id.get() as i64).await? else {
        // QUIRK fix: legacy reported success even when nothing existed.
        return util::reply_error(ctx, i18n::t(&locale, "panel-delete-none"), true).await;
    };

    // F30: remove the Discord message too (best effort, logged inside).
    panel_updater::delete_panel_message(ctx.serenity_context(), &panel).await;
    panel_updater::remove_panel(db, guild_id.get() as i64).await?;

    let embed = serenity::CreateEmbed::new()
        .colour(util::COLOR_SUCCESS)
        .description(i18n::t(&locale, "panel-deleted"));
    util::reply_embed(ctx, embed, true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_create_and_delete_subcommands_and_requires_one() {
        let command = panel();
        assert_eq!(command.name, "panel");
        assert!(command.subcommand_required);
        for name in ["create", "delete"] {
            assert!(
                command.subcommands.iter().any(|sub| sub.name == name),
                "missing subcommand {name}"
            );
        }
        assert_eq!(command.subcommands.len(), 2);
    }
}
