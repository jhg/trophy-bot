use std::collections::HashMap;

use poise::serenity_prelude as serenity;
use sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set,
    TransactionSession, TransactionTrait,
};
use uuid::Uuid;

use crate::bot::{Context, resolver, util};
use crate::entities::role_trophies;
use crate::i18n::{self, LanguageIdentifier};

pub(crate) fn is_everyone(guild_id: i64, role_id: i64) -> bool {
    guild_id == role_id
}

pub(crate) fn role_label(
    locale: &LanguageIdentifier,
    role_id: i64,
    name: Option<&str>,
) -> String {
    match name {
        Some(_) => format!("<@&{role_id}>"),
        None => i18n::t_args(
            locale,
            "common-role-deleted",
            &[("id", role_id.to_string().into())],
        ),
    }
}

pub(crate) fn cached_role_name(ctx: &Context<'_>, role_id: i64) -> Option<Option<String>> {
    ctx.guild().map(|guild| {
        guild
            .roles
            .get(&serenity::RoleId::new(role_id as u64))
            .map(|role| role.name.clone())
    })
}

pub(crate) fn role_choice_label(
    locale: &LanguageIdentifier,
    role_id: i64,
    name: Option<&str>,
) -> String {
    match name {
        Some(name) => name.to_owned(),
        None => i18n::t_args(
            locale,
            "common-role-deleted",
            &[("id", role_id.to_string().into())],
        ),
    }
}

pub(crate) async fn insert_role_awards<C: TransactionTrait + ConnectionTrait>(
    db: &C,
    guild_id: i64,
    role_id: i64,
    trophy_id: Uuid,
    count: u32,
    awarded_by: i64,
) -> anyhow::Result<()> {
    let now = chrono::Utc::now().naive_utc();
    let rows = (0..count).map(|_| role_trophies::ActiveModel {
        id: Set(Uuid::now_v7()),
        guild_id: Set(guild_id),
        role_id: Set(role_id),
        trophy_id: Set(trophy_id),
        awarded_by: Set(Some(awarded_by)),
        awarded_at: Set(now),
        created_at: Set(now),
        updated_at: Set(now),
    });

    let txn = db.begin().await?;
    role_trophies::Entity::insert_many(rows)
        .exec_without_returning(&txn)
        .await?;
    txn.commit().await?;
    Ok(())
}

pub(crate) async fn revoke_role_awards<C: TransactionTrait + ConnectionTrait>(
    db: &C,
    guild_id: i64,
    role_id: i64,
    trophy_id: Uuid,
    count: u64,
) -> anyhow::Result<u64> {
    let txn = db.begin().await?;

    let victim_ids: Vec<Uuid> = role_trophies::Entity::find()
        .select_only()
        .column(role_trophies::Column::Id)
        .filter(role_trophies::Column::GuildId.eq(guild_id))
        .filter(role_trophies::Column::RoleId.eq(role_id))
        .filter(role_trophies::Column::TrophyId.eq(trophy_id))
        .order_by_desc(role_trophies::Column::AwardedAt)
        .order_by_desc(role_trophies::Column::Id)
        .limit(count)
        .into_tuple()
        .all(&txn)
        .await?;

    if victim_ids.is_empty() {
        txn.commit().await?;
        return Ok(0);
    }

    let deleted = role_trophies::Entity::delete_many()
        .filter(role_trophies::Column::Id.is_in(victim_ids))
        .exec(&txn)
        .await?
        .rows_affected;

    txn.commit().await?;
    Ok(deleted)
}

pub(crate) async fn clear_role_awards(
    db: &impl ConnectionTrait,
    guild_id: i64,
    role_id: i64,
) -> anyhow::Result<u64> {
    let result = role_trophies::Entity::delete_many()
        .filter(role_trophies::Column::GuildId.eq(guild_id))
        .filter(role_trophies::Column::RoleId.eq(role_id))
        .exec(db)
        .await?;
    Ok(result.rows_affected)
}

pub(crate) fn role_choices(
    locale: &LanguageIdentifier,
    roles: &[(i64, Option<String>)],
    partial: &str,
) -> Vec<(String, String)> {
    let needle = partial.trim();
    let needle = needle
        .strip_prefix("<@&")
        .and_then(|rest| rest.strip_suffix('>'))
        .unwrap_or(needle)
        .to_lowercase();

    roles
        .iter()
        .filter(|(role_id, name)| {
            needle.is_empty()
                || name
                    .as_ref()
                    .is_some_and(|n| n.to_lowercase().contains(&needle))
                || role_id.to_string().starts_with(&needle)
        })
        .map(|(role_id, name)| {
            let label = role_choice_label(locale, *role_id, name.as_deref());
            (label.chars().take(100).collect(), role_id.to_string())
        })
        .take(resolver::MAX_CHOICES)
        .collect()
}

pub(crate) async fn autocomplete_role_award(
    ctx: Context<'_>,
    partial: &str,
) -> Vec<serenity::AutocompleteChoice> {
    let Some(guild_id) = ctx.guild_id() else {
        return Vec::new();
    };
    let locale = util::locale(&ctx);
    let role_ids: Result<Vec<i64>, sea_orm::DbErr> = role_trophies::Entity::find()
        .filter(role_trophies::Column::GuildId.eq(guild_id.get() as i64))
        .select_only()
        .column(role_trophies::Column::RoleId)
        .distinct()
        .order_by_asc(role_trophies::Column::RoleId)
        .into_tuple()
        .all(&ctx.data().db)
        .await;

    let role_ids = match role_ids {
        Ok(role_ids) => role_ids,
        Err(err) => {
            log::warn!(
                "role award autocomplete query failed (guild={}): {err:#}",
                guild_id.get()
            );
            return Vec::new();
        }
    };

    let live_names: Option<HashMap<i64, String>> = ctx.guild().map(|guild| {
        guild
            .roles
            .iter()
            .map(|(id, role)| (id.get() as i64, role.name.clone()))
            .collect()
    });
    let candidates: Vec<(i64, Option<String>)> = role_ids
        .into_iter()
        .map(|role_id| {
            let name = match &live_names {
                Some(names) => names.get(&role_id).cloned(),
                None => Some(role_id.to_string()),
            };
            (role_id, name)
        })
        .collect();

    role_choices(&locale, &candidates, partial)
        .into_iter()
        .map(|(label, value)| serenity::AutocompleteChoice::new(label, value))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{ActiveModelTrait, DatabaseConnection, PaginatorTrait};

    use crate::domain::normalize::normalize_name;
    use crate::domain::test_support::{fresh_db, insert_guild, now};
    use crate::entities::trophies;

    fn en() -> LanguageIdentifier {
        "en-US".parse().unwrap()
    }

    async fn insert_trophy(db: &DatabaseConnection, guild_id: i64, value: i32) -> Uuid {
        let id = Uuid::now_v7();
        trophies::ActiveModel {
            id: Set(id),
            guild_id: Set(guild_id),
            legacy_id: Set(None),
            creator_user_id: Set(None),
            name: Set(format!("Trophy {id}")),
            normalized_name: Set(normalize_name(&format!("Trophy {id}"))),
            description: Set("d".into()),
            emoji: Set("🏆".into()),
            value: Set(value),
            image: Set(None),
            dedication_user_id: Set(None),
            dedication_text: Set(None),
            details: Set("d".into()),
            signed: Set(false),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(db)
        .await
        .expect("insert trophy");
        id
    }

    fn at(secs: i64) -> chrono::NaiveDateTime {
        chrono::DateTime::from_timestamp(1_700_000_000 + secs, 0)
            .unwrap()
            .naive_utc()
    }

    async fn insert_role_award(
        db: &DatabaseConnection,
        guild_id: i64,
        role_id: i64,
        trophy_id: Uuid,
        awarded_at: chrono::NaiveDateTime,
    ) -> Uuid {
        let id = Uuid::now_v7();
        role_trophies::ActiveModel {
            id: Set(id),
            guild_id: Set(guild_id),
            role_id: Set(role_id),
            trophy_id: Set(trophy_id),
            awarded_by: Set(Some(42)),
            awarded_at: Set(awarded_at),
            created_at: Set(awarded_at),
            updated_at: Set(awarded_at),
        }
        .insert(db)
        .await
        .expect("insert role award");
        id
    }

    #[tokio::test]
    async fn inserts_one_row_per_copy_recording_awarded_by() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        let trophy = insert_trophy(&db, 1, 10).await;

        insert_role_awards(&db, 1, 7, trophy, 3, 42).await.unwrap();

        let rows = role_trophies::Entity::find().all(&db).await.unwrap();
        assert_eq!(rows.len(), 3);
        for row in &rows {
            assert_eq!(row.role_id, 7);
            assert_eq!(row.trophy_id, trophy);
            assert_eq!(row.awarded_by, Some(42));
        }
    }

    #[tokio::test]
    async fn revokes_most_recent_copies_only_for_the_requested_trophy() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        let gold = insert_trophy(&db, 1, 10).await;
        let silver = insert_trophy(&db, 1, 5).await;

        let oldest = insert_role_award(&db, 1, 7, gold, at(0)).await;
        insert_role_award(&db, 1, 7, gold, at(10)).await;
        insert_role_award(&db, 1, 7, gold, at(20)).await;
        let silver_row = insert_role_award(&db, 1, 7, silver, at(30)).await;
        let other_role = insert_role_award(&db, 1, 8, gold, at(40)).await;

        let removed = revoke_role_awards(&db, 1, 7, gold, 2).await.unwrap();
        assert_eq!(removed, 2);

        let remaining: Vec<Uuid> = role_trophies::Entity::find()
            .select_only()
            .column(role_trophies::Column::Id)
            .into_tuple()
            .all(&db)
            .await
            .unwrap();
        assert!(remaining.contains(&oldest));
        assert!(remaining.contains(&silver_row));
        assert!(remaining.contains(&other_role));
        assert_eq!(remaining.len(), 3);
    }

    #[tokio::test]
    async fn revoking_absent_copies_is_zero_and_writes_nothing() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        let trophy = insert_trophy(&db, 1, 10).await;

        assert_eq!(
            revoke_role_awards(&db, 1, 7, trophy, 3).await.unwrap(),
            0
        );
        assert_eq!(role_trophies::Entity::find().count(&db).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn clears_every_copy_of_one_role_only() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        insert_guild(&db, 2).await;
        let here = insert_trophy(&db, 1, 10).await;
        let elsewhere = insert_trophy(&db, 2, 10).await;

        insert_role_award(&db, 1, 7, here, at(0)).await;
        insert_role_award(&db, 1, 7, here, at(1)).await;
        let other_role = insert_role_award(&db, 1, 8, here, at(2)).await;
        let other_guild = insert_role_award(&db, 2, 7, elsewhere, at(3)).await;

        assert_eq!(clear_role_awards(&db, 1, 7).await.unwrap(), 2);

        let remaining: Vec<Uuid> = role_trophies::Entity::find()
            .select_only()
            .column(role_trophies::Column::Id)
            .into_tuple()
            .all(&db)
            .await
            .unwrap();
        assert_eq!(remaining.len(), 2);
        assert!(remaining.contains(&other_role));
        assert!(remaining.contains(&other_guild));
    }

    #[test]
    fn role_choices_filter_by_name_or_id_and_cap_labels() {
        let locale = en();
        let roles = vec![
            (1, Some("Alpha".to_string())),
            (2, Some("Beta".to_string())),
            (3, None),
        ];

        let choices = role_choices(&locale, &roles, "alp");
        assert_eq!(choices, vec![("Alpha".to_string(), "1".to_string())]);

        let choices = role_choices(&locale, &roles, "<@&2>");
        assert_eq!(choices, vec![("Beta".to_string(), "2".to_string())]);

        let choices = role_choices(&locale, &roles, "3");
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].1, "3");
        assert!(choices[0].0.contains('3'));
    }

    #[test]
    fn role_labels_mark_deleted_roles() {
        let locale = en();
        assert_eq!(role_label(&locale, 7, Some("Role")), "<@&7>");
        assert_eq!(
            role_choice_label(&locale, 7, Some("Role")),
            "Role".to_string()
        );
        assert!(role_label(&locale, 7, None).contains('7'));
        assert!(role_choice_label(&locale, 7, None).contains('7'));
    }

    #[test]
    fn everyone_is_the_guild_id() {
        assert!(is_everyone(1, 1));
        assert!(!is_everyone(1, 2));
    }
}
