//! `/leaderboard` — the server's score ranking.
//!
//! Spec: docs/specs/commands-user.md § /leaderboard. All rendering logic
//! lives in the shared `crate::bot::render` module (also used by the panel
//! updater), which implements fixes F13-F16.

use crate::bot::{render, util, Context, Error};
use crate::i18n;

#[derive(Debug, Clone, Copy, poise::ChoiceParameter)]
pub enum LeaderboardKind {
    #[name = "Users"]
    Users,
    #[name = "Roles"]
    Roles,
}

/// Shows the server's leaderboard.
#[poise::command(slash_command, guild_only)]
pub async fn leaderboard(
    ctx: Context<'_>,
    #[description = "Which page to show. Defaults to 1"] page: Option<i64>,
    #[description = "Whether to rank users or roles. Defaults to users"] kind: Option<LeaderboardKind>,
) -> Result<(), Error> {
    let guild_id = util::require_guild_id(&ctx)?;

    // Legacy parity: the reply is publicly deferred (member lookups can
    // exceed the 3-second interaction window on large boards).
    ctx.defer().await?;

    let locale = util::locale(&ctx);
    let (guild_name, role_names) = match ctx.guild() {
        Some(guild) => (
            guild.name.to_string(),
            Some(
                guild
                    .roles
                    .iter()
                    .map(|(id, role)| (id.get() as i64, role.name.clone()))
                    .collect(),
            ),
        ),
        None => (
            i18n::t(&locale, "leaderboard-guild-fallback"),
            None,
        ),
    };

    let embed = match kind.unwrap_or(LeaderboardKind::Users) {
        LeaderboardKind::Users => {
            render::render_leaderboard(
                &ctx.data().db,
                ctx.serenity_context(),
                guild_id,
                &guild_name,
                page.unwrap_or(1),
                &locale,
                true,
            )
            .await?
        }
        LeaderboardKind::Roles => {
            render::render_role_leaderboard(
                &ctx.data().db,
                guild_id.get() as i64,
                role_names.as_ref(),
                &guild_name,
                page.unwrap_or(1),
                &locale,
                true,
            )
            .await?
        }
    };

    util::reply_embed(ctx, embed, false).await
}
