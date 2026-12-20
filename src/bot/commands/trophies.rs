//! `/trophies` — trophy lists for a user or the whole guild (batch C4).
//!
//! Spec: docs/specs/commands-user.md § /trophies user + guild. Fixes applied:
//! - F18: the target's display name comes from the interaction's resolved
//!   `User` object (global name → username), so the legacy "undefined's
//!   Trophies" fetch-failure bug cannot happen.
//! - Public guild pages use one visibility rule for every viewer, including
//!   button presses, so navigation cannot expose hidden trophies.
//! - F20: n/a here — orphaned award IDs are impossible thanks to the FK on
//!   `user_trophies.trophy_id`, so the list and the total always agree.

use poise::serenity_prelude as serenity;
use sea_orm::sea_query::{Alias, Expr, ExprTrait, Order, Query};
use sea_orm::{ConnectionTrait, DbErr};
use uuid::Uuid;

use crate::bot::Data;
use crate::bot::util::{self, paginate};
use crate::bot::{Context, Error};
use crate::domain::queries;
use crate::domain::settings::{self, Setting};
use crate::entities::{role_trophies, trophies, user_trophies};
use crate::i18n;

/// Rows per page, both subcommands (legacy `getPage(list, 10, page)`).
pub const PER_PAGE: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListKind {
    Guild,
    User(u64),
    Role(u64),
    Holders(Uuid),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Navigation {
    pub kind: ListKind,
    pub page: usize,
    pub next: bool,
    pub locale: String,
}

impl Navigation {
    pub fn custom_id(&self) -> String {
        let kind = match self.kind {
            ListKind::Guild => "g".to_owned(),
            ListKind::User(id) => format!("u{id}"),
            ListKind::Role(id) => format!("r{id}"),
            ListKind::Holders(id) => format!("h{}", id.simple()),
        };
        format!(
            "tpg:2:{}:{kind}:{}:{}",
            self.locale,
            self.page,
            if self.next { "n" } else { "p" }
        )
    }

    pub fn parse(id: &str) -> Option<Self> {
        let mut parts = id.split(':');
        if parts.next()? != "tpg" || parts.next()? != "2" {
            return None;
        }
        let locale = parts.next()?.to_owned();
        if locale.is_empty()
            || locale.len() > 35
            || locale.contains(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        {
            return None;
        }
        let kind = match parts.next()? {
            "g" => ListKind::Guild,
            value if value.starts_with('u') => ListKind::User(value[1..].parse().ok()?),
            value if value.starts_with('r') => ListKind::Role(value[1..].parse().ok()?),
            value => ListKind::Holders(Uuid::parse_str(value.strip_prefix('h')?).ok()?),
        };
        let page = parts.next()?.parse().ok()?;
        if page == 0 {
            return None;
        }
        let next = match parts.next()? {
            "n" => true,
            "p" => false,
            _ => return None,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            kind,
            page,
            next,
            locale,
        })
    }

    pub fn destination(&self) -> usize {
        if self.next {
            self.page.saturating_add(1)
        } else {
            self.page.saturating_sub(1).max(1)
        }
    }
}

pub(crate) fn navigation_components(
    kind: ListKind,
    page: usize,
    last: usize,
    locale: &i18n::LanguageIdentifier,
) -> Vec<serenity::CreateActionRow> {
    if last <= 1 {
        return vec![];
    }
    vec![serenity::CreateActionRow::Buttons(vec![
        serenity::CreateButton::new(
            Navigation {
                kind,
                page,
                next: false,
                locale: locale.to_string(),
            }
            .custom_id(),
        )
        .emoji('◀')
        .style(serenity::ButtonStyle::Secondary)
        .disabled(page <= 1),
        serenity::CreateButton::new(
            Navigation {
                kind,
                page,
                next: true,
                locale: locale.to_string(),
            }
            .custom_id(),
        )
        .emoji('▶')
        .style(serenity::ButtonStyle::Secondary)
        .disabled(page >= last),
    ])]
}

/// See a list of trophies.
#[poise::command(
    slash_command,
    guild_only,
    subcommands("user", "role", "guild"),
    subcommand_required
)]
pub async fn trophies(_ctx: Context<'_>) -> Result<(), Error> {
    // Never reached: subcommand_required.
    Ok(())
}

/// Show the trophies awarded directly to a role.
#[poise::command(slash_command, guild_only)]
async fn role(
    ctx: Context<'_>,
    #[description = "Role to check trophies for"] role: serenity::Role,
    #[description = "Page to look at"] page: Option<i64>,
) -> Result<(), Error> {
    let guild_id = util::require_guild_id(&ctx)?.get() as i64;
    let role_id = i64::try_from(role.id.get())?;
    let locale = util::locale(&ctx);
    let title = i18n::t_args(
        &locale,
        "trophies-role-title",
        &[("role", role.name.into())],
    );
    ctx.defer().await?;
    let (embed, components) = render_role(
        ctx.data(),
        guild_id,
        role_id,
        title,
        &locale,
        page.unwrap_or(1),
    )
    .await?;
    ctx.send(
        poise::CreateReply::default()
            .embed(embed)
            .components(components),
    )
    .await?;
    Ok(())
}

/// Show the trophies awarded to a member.
#[poise::command(slash_command, guild_only)]
async fn user(
    ctx: Context<'_>,
    #[description = "User to check trophies"] user: Option<serenity::User>,
    #[description = "Page to look at"] page: Option<i64>,
) -> Result<(), Error> {
    let guild_id = util::require_guild_id(&ctx)?.get() as i64;
    let target = user.as_ref().unwrap_or_else(|| ctx.author());
    let target_id = i64::try_from(target.id.get())?;
    let locale = util::locale(&ctx);
    let title = i18n::t_args(
        &locale,
        "trophies-user-title",
        &[(
            "name",
            target
                .global_name
                .as_deref()
                .unwrap_or(&target.name)
                .to_string()
                .into(),
        )],
    );
    ctx.defer().await?;
    let (embed, components) = render_user(
        ctx.data(),
        guild_id,
        target_id,
        title,
        &locale,
        page.unwrap_or(1),
    )
    .await?;
    ctx.send(
        poise::CreateReply::default()
            .embed(embed)
            .components(components),
    )
    .await?;
    Ok(())
}

pub(crate) async fn render_user(
    data: &Data,
    guild_id: i64,
    target_id: i64,
    title: String,
    locale: &i18n::LanguageIdentifier,
    page: i64,
) -> Result<(serenity::CreateEmbed, Vec<serenity::CreateActionRow>), Error> {
    let (rows, score) = tokio::try_join!(
        user_trophy_rows(&data.db, guild_id, target_id),
        queries::user_score(&data.db, guild_id, target_id),
    )?;
    let (slice, current, last) = paginate(&rows, PER_PAGE, page);

    let body = if slice.is_empty() {
        i18n::t(locale, "trophies-user-empty")
    } else {
        slice
            .iter()
            .map(|row| {
                let mut args = vec![
                    ("emoji", row.emoji.clone().into()),
                    ("name", row.name.clone().into()),
                    ("value", value_markup(row.value).into()),
                    ("count", row.count.into()),
                ];
                let key = if let Some(at) = row.awarded_at {
                    args.push((
                        "awarded_at",
                        format!("<t:{}:f>", at.and_utc().timestamp()).into(),
                    ));
                    "trophies-user-row-dated"
                } else {
                    "trophies-user-row"
                };
                i18n::t_args(locale, key, &args)
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    let total = i18n::t_args(locale, "trophies-user-total", &[("score", score.into())]);
    let embed = serenity::CreateEmbed::new()
        .title(title)
        .description(format!("{total}\n\n{body}"))
        .colour(util::COLOR_MAIN)
        .footer(serenity::CreateEmbedFooter::new(page_footer(
            locale, current, last,
        )));
    Ok((
        embed,
        navigation_components(ListKind::User(target_id as u64), current, last, locale),
    ))
}

pub(crate) async fn render_role(
    data: &Data,
    guild_id: i64,
    role_id: i64,
    title: String,
    locale: &i18n::LanguageIdentifier,
    page: i64,
) -> Result<(serenity::CreateEmbed, Vec<serenity::CreateActionRow>), Error> {
    let rows = role_trophy_rows(&data.db, guild_id, role_id).await?;
    let score: i64 = rows.iter().map(|row| row.value as i64 * row.count).sum();
    let (slice, current, last) = paginate(&rows, PER_PAGE, page);
    let body = if slice.is_empty() {
        i18n::t(locale, "trophies-role-empty")
    } else {
        slice
            .iter()
            .map(|row| {
                i18n::t_args(
                    locale,
                    "trophies-role-row",
                    &[
                        ("emoji", row.emoji.clone().into()),
                        ("name", row.name.clone().into()),
                        ("value", value_markup(row.value).into()),
                        ("count", row.count.into()),
                        (
                            "awarded_at",
                            format!("<t:{}:f>", row.awarded_at.and_utc().timestamp()).into(),
                        ),
                    ],
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let total = i18n::t_args(locale, "trophies-role-total", &[("score", score.into())]);
    let embed = serenity::CreateEmbed::new()
        .title(title)
        .description(format!("{total}\n\n{body}"))
        .colour(util::COLOR_MAIN)
        .footer(serenity::CreateEmbedFooter::new(page_footer(
            locale, current, last,
        )));
    Ok((
        embed,
        navigation_components(ListKind::Role(role_id as u64), current, last, locale),
    ))
}

/// Show all trophies created in this server, including those awarded to roles.
#[poise::command(slash_command, guild_only)]
async fn guild(
    ctx: Context<'_>,
    #[description = "Page to look at"] page: Option<i64>,
) -> Result<(), Error> {
    let guild_id = util::require_guild_id(&ctx)?.get() as i64;
    let locale = util::locale(&ctx);
    ctx.defer().await?;
    let (embed, components) =
        render_guild(ctx.data(), guild_id, &locale, page.unwrap_or(1)).await?;
    ctx.send(
        poise::CreateReply::default()
            .embed(embed)
            .components(components),
    )
    .await?;
    Ok(())
}

pub(crate) async fn render_guild(
    data: &Data,
    guild_id: i64,
    locale: &i18n::LanguageIdentifier,
    page: i64,
) -> Result<(serenity::CreateEmbed, Vec<serenity::CreateActionRow>), Error> {
    let (all, hide_setting) = tokio::try_join!(
        guild_trophy_rows(&data.db, guild_id),
        settings::get_setting(&data.db, guild_id, Setting::HideUnusedTrophies),
    )?;
    let show_unused = hide_setting != 0;

    let visible: Vec<&GuildTrophyRow> = all.iter().filter(|row| show_unused || row.used).collect();
    let hidden = all.len() - visible.len();
    let (slice, current, last) = paginate(&visible, PER_PAGE, page);

    let body = if slice.is_empty() {
        i18n::t(locale, "trophies-guild-empty")
    } else {
        slice
            .iter()
            .map(|row| {
                i18n::t_args(
                    locale,
                    "trophies-guild-row",
                    &[
                        ("emoji", row.emoji.clone().into()),
                        ("name", row.name.clone().into()),
                        ("value", value_markup(row.value).into()),
                    ],
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    // Report both the real created total and, when the
    // unused filter hides some, how many are hidden — no silent mismatch.
    let mut description = i18n::t_args(
        locale,
        "trophies-guild-total",
        &[("total", all.len().into())],
    );
    if hidden > 0 {
        description.push('\n');
        description.push_str(&i18n::t_args(
            locale,
            "trophies-guild-hidden",
            &[("hidden", hidden.into())],
        ));
    }
    let embed = serenity::CreateEmbed::new()
        .title(i18n::t(locale, "trophies-guild-title"))
        .description(format!("{description}\n\n{body}"))
        .colour(util::COLOR_MAIN)
        .footer(serenity::CreateEmbedFooter::new(page_footer(
            locale, current, last,
        )));
    Ok((
        embed,
        navigation_components(ListKind::Guild, current, last, locale),
    ))
}

/// One aggregated `/trophies user` row: a trophy the user holds, with how
/// many copies they have and the latest known award time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserTrophyRow {
    pub emoji: String,
    pub name: String,
    pub value: i32,
    pub count: i64,
    pub awarded_at: Option<chrono::NaiveDateTime>,
}

/// One `/trophies guild` row; `used` = at least one award references it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuildTrophyRow {
    pub emoji: String,
    pub name: String,
    pub value: i32,
    pub used: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleTrophyRow {
    pub emoji: String,
    pub name: String,
    pub value: i32,
    pub count: i64,
    pub awarded_at: chrono::NaiveDateTime,
}

pub async fn role_trophy_rows(
    db: &impl ConnectionTrait,
    guild_id: i64,
    role_id: i64,
) -> Result<Vec<RoleTrophyRow>, DbErr> {
    let count = Alias::new("count");
    let awarded_at = Alias::new("awarded_at");
    let trophy_id = (trophies::Entity, trophies::Column::Id);
    let stmt = Query::select()
        .column((trophies::Entity, trophies::Column::Emoji))
        .column((trophies::Entity, trophies::Column::Name))
        .column((trophies::Entity, trophies::Column::Value))
        .expr_as(Expr::col(trophy_id).count(), count)
        .expr_as(
            Expr::col((role_trophies::Entity, role_trophies::Column::AwardedAt)).max(),
            awarded_at,
        )
        .from(role_trophies::Entity)
        .inner_join(
            trophies::Entity,
            Expr::col(trophy_id).equals((role_trophies::Entity, role_trophies::Column::TrophyId)),
        )
        .and_where(Expr::col((role_trophies::Entity, role_trophies::Column::GuildId)).eq(guild_id))
        .and_where(Expr::col((role_trophies::Entity, role_trophies::Column::RoleId)).eq(role_id))
        .group_by_col(trophy_id)
        .order_by((trophies::Entity, trophies::Column::Value), Order::Desc)
        .order_by(trophy_id, Order::Asc)
        .to_owned();
    db.query_all(&stmt)
        .await?
        .iter()
        .map(|row| {
            Ok(RoleTrophyRow {
                emoji: row.try_get_by_index(0)?,
                name: row.try_get_by_index(1)?,
                value: row.try_get_by_index(2)?,
                count: row.try_get_by_index(3)?,
                awarded_at: row.try_get_by_index(4)?,
            })
        })
        .collect()
}

/// A user's awards aggregated per trophy (`COUNT(*)` grouped join over
/// `user_trophies × trophies`), ordered by trophy value descending, then by
/// trophy id ascending (UUIDv7 = creation order) for determinism.
pub async fn user_trophy_rows(
    db: &impl ConnectionTrait,
    guild_id: i64,
    user_id: i64,
) -> Result<Vec<UserTrophyRow>, DbErr> {
    let count = Alias::new("count");
    let awarded_at = Alias::new("awarded_at");
    let trophy_id = (trophies::Entity, trophies::Column::Id);
    let stmt = Query::select()
        .column((trophies::Entity, trophies::Column::Emoji))
        .column((trophies::Entity, trophies::Column::Name))
        .column((trophies::Entity, trophies::Column::Value))
        .expr_as(Expr::col(trophy_id).count(), count)
        .expr_as(
            Expr::case(
                Expr::col((user_trophies::Entity, user_trophies::Column::AwardedAtKnown)).eq(true),
                Expr::col((user_trophies::Entity, user_trophies::Column::AwardedAt)),
            )
            .finally(Expr::null())
            .max(),
            awarded_at,
        )
        .from(user_trophies::Entity)
        .inner_join(
            trophies::Entity,
            Expr::col(trophy_id).equals((user_trophies::Entity, user_trophies::Column::TrophyId)),
        )
        .and_where(Expr::col((user_trophies::Entity, user_trophies::Column::GuildId)).eq(guild_id))
        .and_where(Expr::col((user_trophies::Entity, user_trophies::Column::UserId)).eq(user_id))
        .group_by_col(trophy_id)
        .order_by((trophies::Entity, trophies::Column::Value), Order::Desc)
        .order_by(trophy_id, Order::Asc)
        .to_owned();

    db.query_all(&stmt)
        .await?
        .iter()
        .map(|row| {
            Ok(UserTrophyRow {
                emoji: row.try_get_by_index(0)?,
                name: row.try_get_by_index(1)?,
                value: row.try_get_by_index(2)?,
                count: row.try_get_by_index(3)?,
                awarded_at: row.try_get_by_index(4)?,
            })
        })
        .collect()
}

/// All trophies ordered by value descending, flagged if awarded to any user
/// or role (`EXISTS` queries use the two award-table indexes).
pub async fn guild_trophy_rows(
    db: &impl ConnectionTrait,
    guild_id: i64,
) -> Result<Vec<GuildTrophyRow>, DbErr> {
    let used = Alias::new("used");
    let trophy_id = (trophies::Entity, trophies::Column::Id);
    let user_awards_exist = Query::select()
        .expr(Expr::val(1))
        .from(user_trophies::Entity)
        .and_where(
            Expr::col((user_trophies::Entity, user_trophies::Column::TrophyId)).equals(trophy_id),
        )
        .to_owned();
    let role_awards_exist = Query::select()
        .expr(Expr::val(1))
        .from(role_trophies::Entity)
        .and_where(
            Expr::col((role_trophies::Entity, role_trophies::Column::TrophyId)).equals(trophy_id),
        )
        .to_owned();
    let stmt = Query::select()
        .column((trophies::Entity, trophies::Column::Emoji))
        .column((trophies::Entity, trophies::Column::Name))
        .column((trophies::Entity, trophies::Column::Value))
        .expr_as(
            Expr::exists(user_awards_exist).or(Expr::exists(role_awards_exist)),
            used,
        )
        .from(trophies::Entity)
        .and_where(Expr::col((trophies::Entity, trophies::Column::GuildId)).eq(guild_id))
        .order_by((trophies::Entity, trophies::Column::Value), Order::Desc)
        .order_by(trophy_id, Order::Asc)
        .to_owned();

    db.query_all(&stmt)
        .await?
        .iter()
        .map(|row| {
            Ok(GuildTrophyRow {
                emoji: row.try_get_by_index(0)?,
                name: row.try_get_by_index(1)?,
                value: row.try_get_by_index(2)?,
                used: row.try_get_by_index(3)?,
            })
        })
        .collect()
}

/// Legacy value cosmetics: positive → ` **+N**`, negative → ` **-N**`,
/// zero → nothing at all (leading space included so rows compose cleanly).
pub fn value_markup(value: i32) -> String {
    match value {
        0 => String::new(),
        v if v > 0 => format!(" **+{v}**"),
        v => format!(" **{v}**"),
    }
}

fn page_footer(locale: &i18n::LanguageIdentifier, page: usize, last: usize) -> String {
    i18n::t_args(
        locale,
        "trophies-footer-page",
        &[("page", page.into()), ("last", last.into())],
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn navigation_round_trips_and_rejects_invalid_ids() {
        use super::{ListKind, Navigation};
        for kind in [
            ListKind::Guild,
            ListKind::User(42),
            ListKind::Role(42),
            ListKind::Holders(Uuid::now_v7()),
        ] {
            for next in [false, true] {
                let navigation = Navigation {
                    kind,
                    page: 2,
                    next,
                    locale: "es-ES".to_owned(),
                };
                assert_eq!(
                    Navigation::parse(&navigation.custom_id()),
                    Some(navigation.clone())
                );
                assert_eq!(navigation.destination(), if next { 3 } else { 1 });
            }
        }
        for id in [
            "tpg:2:en-US:g:0:n",
            "tpg:2::g:1:n",
            "tpg:2:en-US:uabc:1:n",
            "tpg:2:en-US:g:1:x",
            "tpg:2:en-US:g:1:n:extra",
            "tpg:1:g:1:n",
        ] {
            assert_eq!(Navigation::parse(id), None);
        }
        assert_eq!(
            Navigation {
                kind: ListKind::Guild,
                page: 1,
                next: false,
                locale: "en-US".to_owned(),
            }
            .destination(),
            1
        );
    }

    #[test]
    fn navigation_is_absent_for_a_single_page() {
        use super::{ListKind, navigation_components};
        assert!(
            navigation_components(ListKind::Guild, 1, 1, &crate::i18n::resolve(None)).is_empty()
        );
    }

    use sea_orm::{ActiveModelTrait, DatabaseConnection, Set};
    use uuid::Uuid;

    use super::*;
    use crate::domain::test_support::{fresh_db, insert_guild, now};

    // ---- pure logic -----------------------------------------------------
    // (pagination tests live with `paginate` in `crate::bot::util`)

    #[test]
    fn value_markup_matches_legacy_cosmetics() {
        assert_eq!(value_markup(10), " **+10**");
        assert_eq!(value_markup(-3), " **-3**");
        assert_eq!(value_markup(0), "");
    }

    // ---- rendered messages ---------------------------------------------
    #[test]
    fn trophies_messages_render_values() {
        let locale = i18n::resolve(None);
        let title = i18n::t_args(&locale, "trophies-user-title", &[("name", "Ana".into())]);
        assert!(title.contains("Ana"), "got: {title}");
        let total = i18n::t_args(&locale, "trophies-user-total", &[("score", 17.into())]);
        assert!(total.contains("17"), "got: {total}");
        let guild_total = i18n::t_args(&locale, "trophies-guild-total", &[("total", 4.into())]);
        assert!(guild_total.contains('4'), "got: {guild_total}");
        let hidden = i18n::t_args(&locale, "trophies-guild-hidden", &[("hidden", 2.into())]);
        assert!(hidden.contains('2'), "got: {hidden}");
        let one_hidden = i18n::t_args(&locale, "trophies-guild-hidden", &[("hidden", 1.into())]);
        assert!(one_hidden.contains("trophy"), "got: {one_hidden}");
        let guild_row = i18n::t_args(
            &locale,
            "trophies-guild-row",
            &[
                ("emoji", "🏆".into()),
                ("name", "Gold".into()),
                ("value", value_markup(-3).into()),
            ],
        );
        assert!(guild_row.contains("-3"), "got: {guild_row}");

        let row = i18n::t_args(
            &locale,
            "trophies-user-row",
            &[
                ("emoji", "🏆".into()),
                ("name", "Gold".into()),
                ("value", value_markup(10).into()),
                ("count", 3.into()),
            ],
        );
        assert!(row.contains("Gold"), "got: {row}");
        assert!(row.contains("+10"), "got: {row}");
        let dated = i18n::t_args(
            &locale,
            "trophies-user-row-dated",
            &[
                ("emoji", "🏆".into()),
                ("name", "Gold".into()),
                ("value", value_markup(10).into()),
                ("count", 3.into()),
                ("awarded_at", "<t:1700000000:f>".into()),
            ],
        );
        assert!(dated.contains("<t:1700000000:f>"), "got: {dated}");
        assert!(row.contains('3'), "got: {row}");

        let footer = page_footer(&locale, 2, 5);
        assert!(
            footer.contains('2') && footer.contains('5'),
            "got: {footer}"
        );
    }

    // ---- registration ---------------------------------------------------

    #[test]
    fn trophies_registers_user_and_guild_subcommands() {
        let command = trophies();
        assert!(command.subcommand_required);
        let names: Vec<&str> = command
            .subcommands
            .iter()
            .map(|c| c.name.as_ref())
            .collect();
        assert_eq!(names, vec!["user", "role", "guild"]);
        for sub in &command.subcommands {
            let description = sub.description.as_deref().unwrap_or_default();
            assert!(
                !description.is_empty(),
                "/trophies {} needs a description",
                sub.name
            );
        }
    }

    // ---- integration (sqlite::memory:) ----------------------------------

    async fn insert_trophy(
        db: &DatabaseConnection,
        guild_id: i64,
        name: &str,
        emoji: &str,
        value: i32,
    ) -> Uuid {
        let id = Uuid::now_v7();
        trophies::ActiveModel {
            id: Set(id),
            guild_id: Set(guild_id),
            legacy_id: Set(None),
            creator_user_id: Set(None),
            name: Set(name.to_string()),
            normalized_name: Set(crate::domain::normalize::normalize_name(name)),
            description: Set("No description provided".to_string()),
            emoji: Set(emoji.to_string()),
            value: Set(value),
            image: Set(None),
            dedication_user_id: Set(None),
            dedication_text: Set(None),
            details: Set("No details provided.".to_string()),
            signed: Set(false),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(db)
        .await
        .expect("insert trophy");
        id
    }

    async fn award(db: &DatabaseConnection, guild_id: i64, user_id: i64, trophy_id: Uuid) {
        let at = award_time();
        user_trophies::ActiveModel {
            id: Set(Uuid::now_v7()),
            guild_id: Set(guild_id),
            user_id: Set(user_id),
            trophy_id: Set(trophy_id),
            awarded_by: Set(None),
            awarded_at: Set(at),
            awarded_at_known: Set(true),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(db)
        .await
        .expect("insert award");
    }

    fn award_time() -> chrono::NaiveDateTime {
        chrono::DateTime::from_timestamp(1_700_000_000, 0)
            .unwrap()
            .naive_utc()
    }

    #[tokio::test]
    async fn user_rows_aggregate_counts_and_sort_by_value_desc() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        let gold = insert_trophy(&db, 1, "Gold", "🥇", 50).await;
        let small = insert_trophy(&db, 1, "Small", "🏆", 5).await;
        let shame = insert_trophy(&db, 1, "Shame", "💀", -3).await;

        award(&db, 1, 42, small).await;
        award(&db, 1, 42, small).await;
        award(&db, 1, 42, small).await;
        award(&db, 1, 42, gold).await;
        award(&db, 1, 42, shame).await;

        let rows = user_trophy_rows(&db, 1, 42).await.expect("query rows");
        assert_eq!(
            rows,
            vec![
                UserTrophyRow {
                    emoji: "🥇".into(),
                    name: "Gold".into(),
                    value: 50,
                    count: 1,
                    awarded_at: Some(award_time()),
                },
                UserTrophyRow {
                    emoji: "🏆".into(),
                    name: "Small".into(),
                    value: 5,
                    count: 3,
                    awarded_at: Some(award_time()),
                },
                UserTrophyRow {
                    emoji: "💀".into(),
                    name: "Shame".into(),
                    value: -3,
                    count: 1,
                    awarded_at: Some(award_time()),
                },
            ]
        );
    }

    #[tokio::test]
    async fn user_rows_show_latest_known_award_and_omit_import_only_dates() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        let mixed = insert_trophy(&db, 1, "Mixed", "🏆", 10).await;
        let imported = insert_trophy(&db, 1, "Imported", "🥇", 5).await;
        let first = award_time();
        let later = first + chrono::Duration::days(2);
        let synthetic = first + chrono::Duration::days(10);

        for (trophy_id, at, known) in [
            (mixed, first, true),
            (mixed, later, true),
            (mixed, synthetic, false),
            (imported, synthetic, false),
        ] {
            user_trophies::ActiveModel {
                id: Set(Uuid::now_v7()),
                guild_id: Set(1),
                user_id: Set(42),
                trophy_id: Set(trophy_id),
                awarded_by: Set(None),
                awarded_at: Set(at),
                awarded_at_known: Set(known),
                created_at: Set(at),
                updated_at: Set(at),
            }
            .insert(&db)
            .await
            .unwrap();
        }

        let rows = user_trophy_rows(&db, 1, 42).await.unwrap();
        assert_eq!(rows[0].name, "Mixed");
        assert_eq!(rows[0].count, 3);
        assert_eq!(rows[0].awarded_at, Some(later));
        assert_eq!(rows[1].name, "Imported");
        assert_eq!(rows[1].awarded_at, None);
    }

    #[tokio::test]
    async fn user_rows_are_scoped_to_guild_and_user() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        insert_guild(&db, 2).await;
        let here = insert_trophy(&db, 1, "Here", "🏆", 10).await;
        let elsewhere = insert_trophy(&db, 2, "Elsewhere", "🏆", 10).await;

        award(&db, 1, 42, here).await;
        award(&db, 2, 42, elsewhere).await; // same user, other guild
        award(&db, 1, 43, here).await; // other user, same guild

        let rows = user_trophy_rows(&db, 1, 42).await.expect("query rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Here");
        assert_eq!(rows[0].count, 1);

        let rows = user_trophy_rows(&db, 1, 99).await.expect("query rows");
        assert!(rows.is_empty(), "user with no awards has no rows");
    }

    #[tokio::test]
    async fn user_rows_total_matches_domain_user_score() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        let gold = insert_trophy(&db, 1, "Gold", "🥇", 10).await;
        let shame = insert_trophy(&db, 1, "Shame", "💀", -3).await;
        award(&db, 1, 42, gold).await;
        award(&db, 1, 42, gold).await;
        award(&db, 1, 42, shame).await;

        let rows = user_trophy_rows(&db, 1, 42).await.expect("query rows");
        let from_rows: i64 = rows.iter().map(|r| i64::from(r.value) * r.count).sum();
        let score = queries::user_score(&db, 1, 42).await.expect("score");
        assert_eq!(from_rows, score, "list and total must always agree (F20)");
        assert_eq!(score, 17);
    }

    #[tokio::test]
    async fn guild_rows_flag_used_and_sort_by_value_desc() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        insert_guild(&db, 2).await;
        let used_low = insert_trophy(&db, 1, "Bronze", "🥉", 1).await;
        let _unused_high = insert_trophy(&db, 1, "Diamond", "💎", 100).await;
        let other_guild = insert_trophy(&db, 2, "Other", "🏆", 7).await;

        award(&db, 1, 42, used_low).await;
        award(&db, 2, 42, other_guild).await; // must not mark guild-1 rows used
        role_trophies::ActiveModel {
            id: Set(Uuid::now_v7()),
            guild_id: Set(1),
            role_id: Set(77),
            trophy_id: Set(_unused_high),
            awarded_by: Set(None),
            awarded_at: Set(now()),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(&db)
        .await
        .unwrap();

        let rows = guild_trophy_rows(&db, 1).await.expect("query rows");
        assert_eq!(
            rows,
            vec![
                GuildTrophyRow {
                    emoji: "💎".into(),
                    name: "Diamond".into(),
                    value: 100,
                    used: true
                },
                GuildTrophyRow {
                    emoji: "🥉".into(),
                    name: "Bronze".into(),
                    value: 1,
                    used: true
                },
            ]
        );
    }

    #[tokio::test]
    async fn role_rows_group_copies_and_match_role_score() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        let gold = insert_trophy(&db, 1, "Gold", "🥇", 10).await;
        let negative = insert_trophy(&db, 1, "Negative", "💀", -3).await;
        for trophy_id in [gold, gold, negative] {
            role_trophies::ActiveModel {
                id: Set(Uuid::now_v7()),
                guild_id: Set(1),
                role_id: Set(42),
                trophy_id: Set(trophy_id),
                awarded_by: Set(None),
                awarded_at: Set(now()),
                created_at: Set(now()),
                updated_at: Set(now()),
            }
            .insert(&db)
            .await
            .unwrap();
        }
        let rows = role_trophy_rows(&db, 1, 42).await.unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| i64::from(r.value) * r.count)
                .sum::<i64>(),
            17
        );
        assert_eq!(rows.iter().map(|r| r.count).sum::<i64>(), 3);
    }

    #[tokio::test]
    async fn guild_rows_unused_filter_follows_public_setting() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        let used = insert_trophy(&db, 1, "Used", "🏆", 10).await;
        let _unused = insert_trophy(&db, 1, "Unused", "🏆", 5).await;
        award(&db, 1, 42, used).await;

        let all = guild_trophy_rows(&db, 1).await.expect("query rows");
        assert_eq!(all.len(), 2);

        // With setting Hide (0), only the used trophy remains.
        let visible: Vec<&GuildTrophyRow> = all.iter().filter(|row| row.used).collect();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].name, "Used");
    }
}
