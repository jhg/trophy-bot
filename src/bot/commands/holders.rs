//! Public list of users and roles awarded a trophy.

use std::collections::HashMap;

use poise::serenity_prelude as serenity;
use sea_orm::sea_query::{Alias, Expr, ExprTrait, Order, Query};
use sea_orm::{ColumnTrait, ConnectionTrait, DbErr, EntityTrait, QueryFilter};
use uuid::Uuid;

use crate::bot::commands::{self, trophies::ListKind};
use crate::bot::{Context, Error, util};
use crate::entities::{role_trophies, trophies, user_trophies};
use crate::{bot::resolver, i18n};

/// List the users and roles that hold a trophy.
#[poise::command(slash_command, guild_only)]
pub async fn holders(
    ctx: Context<'_>,
    #[description = "Trophy to list recipients for"]
    #[autocomplete = "resolver::autocomplete_trophy"]
    trophy: String,
    #[description = "Page to look at"] page: Option<i64>,
) -> Result<(), Error> {
    let guild_id = util::require_guild_id(&ctx)?.get() as i64;
    let Some(model) =
        resolver::resolve_trophy_or_reply(ctx, guild_id, &trophy, "holders-error-not-found")
            .await?
    else {
        return Ok(());
    };
    ctx.defer().await?;
    let locale = util::locale(&ctx);
    let role_names: HashMap<i64, String> = ctx
        .guild()
        .map(|guild| {
            guild
                .roles
                .iter()
                .map(|(id, role)| (id.get() as i64, role.name.clone()))
                .collect()
        })
        .unwrap_or_default();
    let (embed, components) = render(
        &ctx.data().db,
        guild_id,
        model.id,
        &locale,
        page.unwrap_or(1),
        Some(&role_names),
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

/// One row per user; duplicate awards are counted, not repeated.
pub(crate) async fn holder_rows(
    db: &impl ConnectionTrait,
    guild_id: i64,
    trophy_id: Uuid,
) -> Result<Vec<(i64, i64)>, DbErr> {
    let statement = Query::select()
        .column(user_trophies::Column::UserId)
        .expr_as(
            Expr::col(user_trophies::Column::Id).count(),
            Alias::new("copies"),
        )
        .from(user_trophies::Entity)
        .and_where(Expr::col(user_trophies::Column::GuildId).eq(guild_id))
        .and_where(Expr::col(user_trophies::Column::TrophyId).eq(trophy_id))
        .group_by_col(user_trophies::Column::UserId)
        .order_by(Alias::new("copies"), Order::Desc)
        .order_by(user_trophies::Column::UserId, Order::Asc)
        .to_owned();
    db.query_all(&statement)
        .await?
        .iter()
        .map(|row| Ok((row.try_get_by_index(0)?, row.try_get_by_index(1)?)))
        .collect()
}

/// One row per role; duplicate awards are counted, not repeated.
pub(crate) async fn role_holder_rows(
    db: &impl ConnectionTrait,
    guild_id: i64,
    trophy_id: Uuid,
) -> Result<Vec<(i64, i64)>, DbErr> {
    let statement = Query::select()
        .column(role_trophies::Column::RoleId)
        .expr_as(
            Expr::col(role_trophies::Column::Id).count(),
            Alias::new("copies"),
        )
        .from(role_trophies::Entity)
        .and_where(Expr::col(role_trophies::Column::GuildId).eq(guild_id))
        .and_where(Expr::col(role_trophies::Column::TrophyId).eq(trophy_id))
        .group_by_col(role_trophies::Column::RoleId)
        .order_by(Alias::new("copies"), Order::Desc)
        .order_by(role_trophies::Column::RoleId, Order::Asc)
        .to_owned();
    db.query_all(&statement)
        .await?
        .iter()
        .map(|row| Ok((row.try_get_by_index(0)?, row.try_get_by_index(1)?)))
        .collect()
}

pub(crate) async fn render(
    db: &impl ConnectionTrait,
    guild_id: i64,
    trophy_id: Uuid,
    locale: &i18n::LanguageIdentifier,
    page: i64,
    role_names: Option<&HashMap<i64, String>>,
) -> Result<(serenity::CreateEmbed, Vec<serenity::CreateActionRow>), Error> {
    let model = trophies::Entity::find_by_id(trophy_id)
        .filter(trophies::Column::GuildId.eq(guild_id))
        .one(db)
        .await?;
    let Some(model) = model else {
        return Ok((
            serenity::CreateEmbed::new()
                .title(i18n::t(locale, "holders-gone-title"))
                .description(i18n::t(locale, "holders-gone-description"))
                .colour(util::COLOR_MAIN),
            vec![],
        ));
    };
    let (rows, roles) = tokio::try_join!(
        holder_rows(db, guild_id, trophy_id),
        role_holder_rows(db, guild_id, trophy_id),
    )?;
    let page_size = commands::trophies::PER_PAGE;
    let last = rows
        .len()
        .div_ceil(page_size)
        .max(roles.len().div_ceil(page_size))
        .max(1);
    let current = usize::try_from(std::cmp::max(page, 1))
        .unwrap_or(usize::MAX)
        .min(last);
    let start = (current - 1) * page_size;
    let user_body = if rows.is_empty() {
        i18n::t(locale, "holders-empty")
    } else {
        rows.iter()
            .skip(start)
            .take(page_size)
            .map(|(user_id, count)| {
                i18n::t_args(
                    locale,
                    "holders-row",
                    &[
                        ("user", format!("<@{user_id}>").into()),
                        ("count", (*count).into()),
                    ],
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let role_body = if roles.is_empty() {
        i18n::t(locale, "holders-empty")
    } else {
        roles
            .iter()
            .skip(start)
            .take(page_size)
            .map(|(role_id, count)| {
                let role = match role_names {
                    Some(names) => names.get(role_id).cloned().unwrap_or_else(|| {
                        i18n::t_args(locale, "common-role-deleted", &[("id", (*role_id).into())])
                    }),
                    None => format!("<@&{role_id}>"),
                };
                i18n::t_args(
                    locale,
                    "holders-role-row",
                    &[("role", role.into()), ("count", (*count).into())],
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let body = format!(
        "{}\n\n{}",
        i18n::t_args(
            locale,
            "holders-user-section",
            &[("rows", user_body.into())]
        ),
        i18n::t_args(
            locale,
            "holders-role-section",
            &[("rows", role_body.into())]
        ),
    );
    let embed = serenity::CreateEmbed::new()
        .title(i18n::t_args(
            locale,
            "holders-title",
            &[("trophy", model.name.into())],
        ))
        .description(i18n::t_args(
            locale,
            "holders-description",
            &[
                ("users", rows.len().into()),
                ("roles", roles.len().into()),
                ("rows", body.into()),
            ],
        ))
        .colour(util::COLOR_MAIN)
        .footer(serenity::CreateEmbedFooter::new(i18n::t_args(
            locale,
            "trophies-footer-page",
            &[("page", current.into()), ("last", last.into())],
        )));
    Ok((
        embed,
        commands::trophies::navigation_components(
            ListKind::Holders(trophy_id),
            current,
            last,
            locale,
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::test_support::{fresh_db, insert_guild, now};
    use sea_orm::{ActiveModelTrait, Set};

    fn without_bidi_isolates(text: &str) -> String {
        text.chars()
            .filter(|ch| !matches!(ch, '\u{2068}' | '\u{2069}'))
            .collect()
    }

    #[tokio::test]
    async fn groups_copies_and_scopes_to_guild_and_trophy() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        insert_guild(&db, 2).await;
        let trophy_id = Uuid::now_v7();
        let other_id = Uuid::now_v7();
        for (guild, id) in [(1, trophy_id), (1, other_id), (2, Uuid::now_v7())] {
            trophies::ActiveModel {
                id: Set(id),
                guild_id: Set(guild),
                normalized_name: Set(id.to_string()),
                name: Set("Test".into()),
                description: Set(String::new()),
                emoji: Set("🏆".into()),
                value: Set(1),
                details: Set(String::new()),
                signed: Set(false),
                created_at: Set(now()),
                updated_at: Set(now()),
                ..Default::default()
            }
            .insert(&db)
            .await
            .unwrap();
        }
        for (guild, id, user) in [
            (1, trophy_id, 42),
            (1, trophy_id, 42),
            (1, trophy_id, 7),
            (1, other_id, 8),
        ] {
            user_trophies::ActiveModel {
                id: Set(Uuid::now_v7()),
                guild_id: Set(guild),
                trophy_id: Set(id),
                user_id: Set(user),
                awarded_at: Set(now()),
                awarded_at_known: Set(true),
                created_at: Set(now()),
                updated_at: Set(now()),
                ..Default::default()
            }
            .insert(&db)
            .await
            .unwrap();
        }
        for role_id in [8, 8, 9] {
            role_trophies::ActiveModel {
                id: Set(Uuid::now_v7()),
                guild_id: Set(1),
                role_id: Set(role_id),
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
        assert_eq!(
            holder_rows(&db, 1, trophy_id).await.unwrap(),
            vec![(42, 2), (7, 1)]
        );
        assert!(holder_rows(&db, 2, trophy_id).await.unwrap().is_empty());
        assert_eq!(
            role_holder_rows(&db, 1, trophy_id).await.unwrap(),
            vec![(8, 2), (9, 1)]
        );
        assert!(
            role_holder_rows(&db, 2, trophy_id)
                .await
                .unwrap()
                .is_empty()
        );

        let locale = i18n::resolve(None);
        let (embed, _) = render(&db, 1, trophy_id, &locale, 1, None).await.unwrap();
        let description = without_bidi_isolates(
            serde_json::to_value(embed).unwrap()["description"]
                .as_str()
                .unwrap(),
        );
        assert!(
            description.contains("Users: **2** · Roles: **2**"),
            "{description:?}"
        );
        assert!(description.contains("<@42> ×2"));
        assert!(description.contains("<@&8> ×2"));

        let names = HashMap::new();
        let (embed, _) = render(&db, 1, trophy_id, &locale, 1, Some(&names))
            .await
            .unwrap();
        let description = without_bidi_isolates(
            serde_json::to_value(embed).unwrap()["description"]
                .as_str()
                .unwrap(),
        );
        assert!(description.contains("deleted role (8)"));
    }

    #[tokio::test]
    async fn empty_and_removed_trophy_render_without_navigation() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        let id = Uuid::now_v7();
        let locale = i18n::resolve(None);
        let (removed, buttons) = render(&db, 1, id, &locale, 1, None).await.unwrap();
        assert!(buttons.is_empty());
        assert_eq!(
            serde_json::to_value(removed).unwrap()["title"],
            i18n::t(&locale, "holders-gone-title")
        );

        trophies::ActiveModel {
            id: Set(id),
            guild_id: Set(1),
            normalized_name: Set("test".into()),
            name: Set("Test".into()),
            description: Set(String::new()),
            emoji: Set("🏆".into()),
            value: Set(1),
            details: Set(String::new()),
            signed: Set(false),
            created_at: Set(now()),
            updated_at: Set(now()),
            ..Default::default()
        }
        .insert(&db)
        .await
        .unwrap();
        let (empty, buttons) = render(&db, 1, id, &locale, 99, None).await.unwrap();
        assert!(buttons.is_empty());
        assert!(
            serde_json::to_value(empty).unwrap()["description"]
                .as_str()
                .unwrap()
                .contains(&i18n::t(&locale, "holders-empty"))
        );
    }
}
