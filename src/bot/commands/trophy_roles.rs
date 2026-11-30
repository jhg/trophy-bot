use poise::serenity_prelude as serenity;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
    QueryOrder, Set,
};
use uuid::Uuid;

use crate::bot::{Context, Error, resolver, util};
use crate::domain::role_rule_lock;
use crate::entities::{trophies, trophy_role_rules as rules};
use crate::i18n;

const MAX_RULES: u64 = 200;

/// Manage roles granted by trophies.
#[poise::command(
    slash_command,
    guild_only,
    rename = "trophy-roles",
    default_member_permissions = "MANAGE_GUILD",
    required_permissions = "MANAGE_GUILD",
    subcommands("add", "list", "remove"),
    subcommand_required
)]
pub async fn trophy_roles(_ctx: Context<'_>) -> Result<(), Error> {
    Ok(())
}

/// Link a trophy to a role it permanently grants.
#[poise::command(slash_command, guild_only)]
async fn add(
    ctx: Context<'_>,
    #[description = "Trophy that grants the role"]
    #[autocomplete = "resolver::autocomplete_trophy"]
    trophy: String,
    #[description = "Role granted by the trophy"] role: serenity::Role,
) -> Result<(), Error> {
    let guild_id = util::require_guild_id(&ctx)?.get() as i64;
    let locale = util::locale(&ctx);
    let Some(trophy) =
        resolver::resolve_trophy_or_reply(ctx, guild_id, &trophy, "award-error-not-found").await?
    else {
        return Ok(());
    };
    let role_id = role.id.get() as i64;
    let outcome = add_rule(&ctx.data().db, guild_id, trophy.id, role_id).await?;
    match outcome {
        AddRuleOutcome::Duplicate => {
            return util::reply_error(ctx, i18n::t(&locale, "trophy-roles-duplicate"), true).await;
        }
        AddRuleOutcome::LimitReached => {
            return util::reply_error(
                ctx,
                i18n::t_args(
                    &locale,
                    "trophy-roles-limit",
                    &[("max", (MAX_RULES as i64).into())],
                ),
                true,
            )
            .await;
        }
        AddRuleOutcome::Added => {}
    }
    util::reply_embed(
        ctx,
        serenity::CreateEmbed::new()
            .description(i18n::t_args(
                &locale,
                "trophy-roles-added",
                &[
                    ("trophy", trophy.name.into()),
                    ("role", format!("<@&{role_id}>").into()),
                ],
            ))
            .colour(util::COLOR_SUCCESS),
        true,
    )
    .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddRuleOutcome {
    Added,
    Duplicate,
    LimitReached,
}

async fn add_rule(
    db: &DatabaseConnection,
    guild_id: i64,
    trophy_id: Uuid,
    role_id: i64,
) -> anyhow::Result<AddRuleOutcome> {
    let txn = role_rule_lock::begin(db, guild_id, false).await?;
    if rules::Entity::find()
        .filter(rules::Column::GuildId.eq(guild_id))
        .filter(rules::Column::TrophyId.eq(trophy_id))
        .filter(rules::Column::RoleId.eq(role_id))
        .one(&txn)
        .await?
        .is_some()
    {
        return Ok(AddRuleOutcome::Duplicate);
    }
    if rules::Entity::find()
        .filter(rules::Column::GuildId.eq(guild_id))
        .count(&txn)
        .await?
        >= MAX_RULES
    {
        return Ok(AddRuleOutcome::LimitReached);
    }
    let now = chrono::Utc::now().naive_utc();
    rules::ActiveModel {
        id: Set(Uuid::now_v7()),
        guild_id: Set(guild_id),
        trophy_id: Set(trophy_id),
        role_id: Set(role_id),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(&txn)
    .await?;
    txn.commit().await?;
    Ok(AddRuleOutcome::Added)
}

/// List configured trophy roles.
#[poise::command(slash_command, guild_only)]
async fn list(ctx: Context<'_>, #[description = "Page"] page: Option<i64>) -> Result<(), Error> {
    let guild_id = util::require_guild_id(&ctx)?.get() as i64;
    let locale = util::locale(&ctx);
    let rows = rules::Entity::find()
        .filter(rules::Column::GuildId.eq(guild_id))
        .order_by_asc(rules::Column::TrophyId)
        .order_by_asc(rules::Column::RoleId)
        .all(&ctx.data().db)
        .await?;
    let (slice, current, last) = util::paginate(&rows, 5, page.unwrap_or(1));
    let ids: Vec<Uuid> = slice.iter().map(|row| row.trophy_id).collect();
    let names: std::collections::HashMap<Uuid, String> = if ids.is_empty() {
        Default::default()
    } else {
        trophies::Entity::find()
            .filter(trophies::Column::Id.is_in(ids))
            .all(&ctx.data().db)
            .await?
            .into_iter()
            .map(|trophy| (trophy.id, trophy.name))
            .collect()
    };
    let lines: Vec<String> = slice
        .iter()
        .map(|row| {
            i18n::t_args(
                &locale,
                "trophy-roles-entry",
                &[
                    (
                        "trophy",
                        names
                            .get(&row.trophy_id)
                            .cloned()
                            .unwrap_or_else(|| "?".to_owned())
                            .into(),
                    ),
                    ("role", format!("<@&{}>", row.role_id).into()),
                ],
            )
        })
        .collect();
    let body = if lines.is_empty() {
        i18n::t(&locale, "trophy-roles-empty")
    } else {
        lines.join("\n")
    };
    let embed = serenity::CreateEmbed::new()
        .title(i18n::t(&locale, "trophy-roles-title"))
        .description(body)
        .footer(serenity::CreateEmbedFooter::new(i18n::t_args(
            &locale,
            "trophy-roles-page",
            &[("page", current.into()), ("last", last.into())],
        )))
        .colour(util::COLOR_MAIN);
    util::reply_embed(ctx, embed, true).await
}

/// Remove one trophy-to-role link. Existing role grants are permanent.
#[poise::command(slash_command, guild_only)]
async fn remove(
    ctx: Context<'_>,
    #[description = "Trophy linked to the role"]
    #[autocomplete = "resolver::autocomplete_trophy"]
    trophy: String,
    #[description = "Role mention or ID"] role: String,
) -> Result<(), Error> {
    let guild_id = util::require_guild_id(&ctx)?.get() as i64;
    let locale = util::locale(&ctx);
    let Some(trophy) =
        resolver::resolve_trophy_or_reply(ctx, guild_id, &trophy, "award-error-not-found").await?
    else {
        return Ok(());
    };
    let Some(role_id) = crate::bot::commands::rewards::parse_role_ref(&role) else {
        return util::reply_error(ctx, i18n::t(&locale, "trophy-roles-invalid-role"), true).await;
    };
    let result = rules::Entity::delete_many()
        .filter(rules::Column::GuildId.eq(guild_id))
        .filter(rules::Column::TrophyId.eq(trophy.id))
        .filter(rules::Column::RoleId.eq(role_id))
        .exec(&ctx.data().db)
        .await?;
    let key = if result.rows_affected == 0 {
        "trophy-roles-not-found"
    } else {
        "trophy-roles-removed"
    };
    util::reply_embed(
        ctx,
        serenity::CreateEmbed::new()
            .description(i18n::t(&locale, key))
            .colour(util::COLOR_MAIN),
        true,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::test_support::{fresh_db, insert_guild, now};
    use crate::entities::trophy_role_rules;

    async fn trophy(db: &DatabaseConnection, guild_id: i64) -> Uuid {
        let id = Uuid::now_v7();
        trophies::ActiveModel {
            id: Set(id),
            guild_id: Set(guild_id),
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
        .insert(db)
        .await
        .unwrap();
        id
    }

    #[tokio::test]
    async fn mappings_are_many_to_many_and_exact_duplicates_are_rejected() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        let first = trophy(&db, 1).await;
        let second = trophy(&db, 1).await;
        assert_eq!(
            add_rule(&db, 1, first, 10).await.unwrap(),
            AddRuleOutcome::Added
        );
        assert_eq!(
            add_rule(&db, 1, first, 11).await.unwrap(),
            AddRuleOutcome::Added
        );
        assert_eq!(
            add_rule(&db, 1, second, 10).await.unwrap(),
            AddRuleOutcome::Added
        );
        assert_eq!(
            add_rule(&db, 1, first, 10).await.unwrap(),
            AddRuleOutcome::Duplicate
        );
        assert_eq!(
            trophy_role_rules::Entity::find()
                .filter(trophy_role_rules::Column::GuildId.eq(1))
                .count(&db)
                .await
                .unwrap(),
            3
        );
    }
}
