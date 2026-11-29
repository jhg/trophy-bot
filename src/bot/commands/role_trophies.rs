use poise::serenity_prelude as serenity;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
    QueryOrder, Set,
};
use uuid::Uuid;

use crate::bot::{Context, Error, resolver, util};
use crate::domain::role_rule_lock;
use crate::entities::{role_rewards, role_trophy_rules as rules, trophies};
use crate::i18n;

const MAX_RULES: u64 = 200;

#[derive(Debug, Clone, Copy, poise::ChoiceParameter)]
pub enum Mode {
    #[name = "Once per user"]
    Once,
    #[name = "Each time the role is gained"]
    OnReacquire,
}

/// Manage automatic trophies granted by roles.
#[poise::command(
    slash_command,
    guild_only,
    rename = "role-trophies",
    default_member_permissions = "MANAGE_GUILD",
    required_permissions = "MANAGE_GUILD",
    subcommands("add", "list", "remove"),
    subcommand_required
)]
pub async fn role_trophies(_ctx: Context<'_>) -> Result<(), Error> {
    Ok(())
}

/// Link a role to a trophy.
#[poise::command(slash_command, guild_only)]
async fn add(
    ctx: Context<'_>,
    #[description = "Role that grants the trophy"] role: serenity::Role,
    #[description = "Trophy to grant"]
    #[autocomplete = "resolver::autocomplete_trophy"]
    trophy: String,
    #[description = "How often to grant it"] mode: Option<Mode>,
) -> Result<(), Error> {
    let guild_id = util::require_guild_id(&ctx)?.get() as i64;
    let locale = util::locale(&ctx);
    let Some(trophy) =
        resolver::resolve_trophy_or_reply(ctx, guild_id, &trophy, "award-error-not-found").await?
    else {
        return Ok(());
    };
    let role_id = role.id.get() as i64;
    let repeat = matches!(mode, Some(Mode::OnReacquire));
    let outcome = add_rule(&ctx.data().db, guild_id, role_id, trophy.id, repeat).await?;
    if let Some(key) = match outcome {
        AddRuleOutcome::Added => None,
        AddRuleOutcome::RewardConflict => Some("role-trophies-conflict-reward"),
        AddRuleOutcome::Duplicate => Some("role-trophies-duplicate"),
        AddRuleOutcome::LimitReached => Some("role-trophies-limit"),
    } {
        return util::reply_error(ctx, i18n::t(&locale, key), true).await;
    }
    let key = if ctx.data().members_intent {
        "role-trophies-added"
    } else {
        "role-trophies-added-inactive"
    };
    let mode = i18n::t(
        &locale,
        if repeat {
            "role-trophies-mode-repeat"
        } else {
            "role-trophies-mode-once"
        },
    );
    let message = i18n::t_args(
        &locale,
        key,
        &[
            ("role", format!("<@&{role_id}>").into()),
            ("trophy", trophy.name.into()),
            ("mode", mode.into()),
        ],
    );
    util::reply_embed(
        ctx,
        serenity::CreateEmbed::new()
            .description(message)
            .colour(util::COLOR_SUCCESS),
        true,
    )
    .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddRuleOutcome {
    Added,
    RewardConflict,
    Duplicate,
    LimitReached,
}

async fn add_rule(
    db: &DatabaseConnection,
    guild_id: i64,
    role_id: i64,
    trophy_id: Uuid,
    repeat: bool,
) -> anyhow::Result<AddRuleOutcome> {
    let txn = role_rule_lock::begin(db, guild_id, false).await?;
    if role_rewards::Entity::find()
        .filter(role_rewards::Column::GuildId.eq(guild_id))
        .filter(role_rewards::Column::RoleId.eq(role_id))
        .one(&txn)
        .await?
        .is_some()
    {
        return Ok(AddRuleOutcome::RewardConflict);
    }
    if rules::Entity::find()
        .filter(rules::Column::GuildId.eq(guild_id))
        .filter(rules::Column::RoleId.eq(role_id))
        .filter(rules::Column::TrophyId.eq(trophy_id))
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
        role_id: Set(role_id),
        trophy_id: Set(trophy_id),
        repeat: Set(repeat),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(&txn)
    .await?;
    txn.commit().await?;
    Ok(AddRuleOutcome::Added)
}

/// List configured role trophies.
#[poise::command(slash_command, guild_only)]
async fn list(ctx: Context<'_>, #[description = "Page"] page: Option<i64>) -> Result<(), Error> {
    let guild_id = util::require_guild_id(&ctx)?.get() as i64;
    let locale = util::locale(&ctx);
    let rows = rules::Entity::find()
        .filter(rules::Column::GuildId.eq(guild_id))
        .order_by_asc(rules::Column::RoleId)
        .all(&ctx.data().db)
        .await?;
    let (slice, current, last) = util::paginate(&rows, 5, page.unwrap_or(1));
    let mut lines = Vec::new();
    for row in slice {
        let name = trophies::Entity::find_by_id(row.trophy_id)
            .one(&ctx.data().db)
            .await?
            .map_or_else(|| "?".to_owned(), |t| t.name);
        let mode = i18n::t(
            &locale,
            if row.repeat {
                "role-trophies-mode-repeat"
            } else {
                "role-trophies-mode-once"
            },
        );
        lines.push(i18n::t_args(
            &locale,
            "role-trophies-entry",
            &[
                ("role", format!("<@&{}>", row.role_id).into()),
                ("trophy", name.into()),
                ("mode", mode.into()),
            ],
        ));
    }
    let body = if lines.is_empty() {
        i18n::t(&locale, "role-trophies-empty")
    } else {
        lines.join("\n")
    };
    let key = if ctx.data().members_intent {
        "role-trophies-active"
    } else {
        "role-trophies-inactive"
    };
    let embed = serenity::CreateEmbed::new()
        .title(i18n::t(&locale, "role-trophies-title"))
        .description(body)
        .footer(serenity::CreateEmbedFooter::new(i18n::t_args(
            &locale,
            key,
            &[("page", current.into()), ("last", last.into())],
        )))
        .colour(util::COLOR_MAIN);
    util::reply_embed(ctx, embed, true).await
}

/// Remove a role-to-trophy link.
#[poise::command(slash_command, guild_only)]
async fn remove(
    ctx: Context<'_>,
    #[description = "Role ID or mention"] role: String,
    #[description = "Linked trophy"]
    #[autocomplete = "resolver::autocomplete_trophy"]
    trophy: String,
) -> Result<(), Error> {
    let guild_id = util::require_guild_id(&ctx)?.get() as i64;
    let locale = util::locale(&ctx);
    let role_id = role
        .trim()
        .strip_prefix("<@&")
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(role.trim())
        .parse::<i64>();
    let Ok(role_id) = role_id else {
        return util::reply_error(ctx, i18n::t(&locale, "role-trophies-invalid-role"), true).await;
    };
    let Some(trophy) =
        resolver::resolve_trophy_or_reply(ctx, guild_id, &trophy, "award-error-not-found").await?
    else {
        return Ok(());
    };
    let result = rules::Entity::delete_many()
        .filter(rules::Column::GuildId.eq(guild_id))
        .filter(rules::Column::RoleId.eq(role_id))
        .filter(rules::Column::TrophyId.eq(trophy.id))
        .exec(&ctx.data().db)
        .await?;
    let key = if result.rows_affected == 0 {
        "role-trophies-not-found"
    } else {
        "role-trophies-removed"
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
    use crate::bot::commands::rewards::{AddOutcome, add_reward};
    use crate::domain::test_support::{fresh_db, insert_guild, now};
    use crate::migrations::Migrator;
    use sea_orm::{ConnectOptions, Database};
    use sea_orm_migration::MigratorTrait;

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
    async fn rule_add_checks_conflicts_duplicates_and_limit() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        let id = trophy(&db, 1).await;
        assert_eq!(add_reward(&db, 1, 42, 1).await.unwrap(), AddOutcome::Added);
        assert_eq!(
            add_rule(&db, 1, 42, id, false).await.unwrap(),
            AddRuleOutcome::RewardConflict
        );
        assert_eq!(
            add_rule(&db, 1, 43, id, false).await.unwrap(),
            AddRuleOutcome::Added
        );
        assert_eq!(
            add_rule(&db, 1, 43, id, false).await.unwrap(),
            AddRuleOutcome::Duplicate
        );
        assert_eq!(
            add_reward(&db, 1, 43, 2).await.unwrap(),
            AddOutcome::RoleTrophyConflict
        );
        for role in 44..243 {
            assert_eq!(
                add_rule(&db, 1, role, id, false).await.unwrap(),
                AddRuleOutcome::Added
            );
        }
        assert_eq!(
            add_rule(&db, 1, 243, id, false).await.unwrap(),
            AddRuleOutcome::LimitReached
        );
    }

    #[tokio::test]
    async fn concurrent_rule_and_reward_adds_cannot_claim_same_role() {
        let path = std::env::temp_dir().join(format!("trophy-role-race-{}.sqlite", Uuid::now_v7()));
        let url = format!("sqlite://{}?mode=rwc", path.display());
        let mut options = ConnectOptions::new(url.clone());
        options.max_connections(2).sqlx_logging(false);
        let first = Database::connect(options).await.unwrap();
        Migrator::up(&first, None).await.unwrap();
        insert_guild(&first, 1).await;
        let id = trophy(&first, 1).await;
        let mut options = ConnectOptions::new(url);
        options.max_connections(2).sqlx_logging(false);
        let second = Database::connect(options).await.unwrap();

        let (rule, reward) = tokio::join!(
            add_rule(&first, 1, 42, id, false),
            add_reward(&second, 1, 42, 1)
        );
        let rule = rule.unwrap();
        let reward = reward.unwrap();
        assert!(matches!(
            (rule, reward),
            (AddRuleOutcome::Added, AddOutcome::RoleTrophyConflict)
                | (AddRuleOutcome::RewardConflict, AddOutcome::Added)
        ));

        insert_guild(&first, 2).await;
        let second_trophy = trophy(&first, 2).await;
        let now = now();
        rules::Entity::insert_many((0..199).map(|offset| rules::ActiveModel {
            id: Set(Uuid::now_v7()),
            guild_id: Set(2),
            role_id: Set(1_000 + offset),
            trophy_id: Set(second_trophy),
            repeat: Set(false),
            created_at: Set(now),
            updated_at: Set(now),
        }))
        .exec(&first)
        .await
        .unwrap();
        let (left, right) = tokio::join!(
            add_rule(&first, 2, 2_000, second_trophy, false),
            add_rule(&second, 2, 2_001, second_trophy, false)
        );
        assert!(matches!(
            (left.unwrap(), right.unwrap()),
            (AddRuleOutcome::Added, AddRuleOutcome::LimitReached)
                | (AddRuleOutcome::LimitReached, AddRuleOutcome::Added)
        ));
        assert_eq!(
            rules::Entity::find()
                .filter(rules::Column::GuildId.eq(2))
                .count(&first)
                .await
                .unwrap(),
            MAX_RULES
        );

        insert_guild(&first, 3).await;
        let third_trophy = trophy(&first, 3).await;
        let (left, right) = tokio::join!(
            add_rule(&first, 3, 42, third_trophy, false),
            add_rule(&second, 3, 42, third_trophy, false)
        );
        assert!(matches!(
            (left.unwrap(), right.unwrap()),
            (AddRuleOutcome::Added, AddRuleOutcome::Duplicate)
                | (AddRuleOutcome::Duplicate, AddRuleOutcome::Added)
        ));
        drop(first);
        drop(second);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn discord_payload_exposes_mode_choices_and_subcommands() {
        let payload = poise::builtins::create_application_commands(&[role_trophies()]);
        let json = serde_json::to_value(payload).unwrap();
        let command = &json[0];
        assert_eq!(command["name"], "role-trophies");
        let options = command["options"].as_array().unwrap();
        assert!(options.iter().any(|option| option["name"] == "list"));
        assert!(options.iter().any(|option| option["name"] == "remove"));
        let add = options
            .iter()
            .find(|option| option["name"] == "add")
            .unwrap();
        let mode = add["options"]
            .as_array()
            .unwrap()
            .iter()
            .find(|option| option["name"] == "mode")
            .unwrap();
        assert_eq!(mode["required"], false);
        assert_eq!(mode["choices"].as_array().unwrap().len(), 2);
    }
}
