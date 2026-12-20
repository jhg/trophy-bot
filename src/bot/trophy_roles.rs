//! Permanent role entitlements granted by newly awarded trophies.

use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, Set};
use uuid::Uuid;

use crate::entities::{trophy_role_grants as grants, trophy_role_rules as rules};

/// Record the configured roles for newly awarded trophies in the same
/// transaction as the awards. Existing trophies are intentionally not
/// backfilled when a rule is added.
pub async fn record_grants<C: ConnectionTrait>(
    db: &C,
    guild_id: i64,
    user_id: i64,
    trophy_ids: &[Uuid],
    granted_at: chrono::NaiveDateTime,
) -> anyhow::Result<()> {
    if trophy_ids.is_empty() {
        return Ok(());
    }
    let linked = rules::Entity::find()
        .filter(rules::Column::GuildId.eq(guild_id))
        .filter(rules::Column::TrophyId.is_in(trophy_ids.iter().copied()))
        .all(db)
        .await?;
    if linked.is_empty() {
        return Ok(());
    }
    let rows = linked.into_iter().map(|rule| grants::ActiveModel {
        guild_id: Set(guild_id),
        user_id: Set(user_id),
        role_id: Set(rule.role_id),
        trophy_id: Set(rule.trophy_id),
        granted_at: Set(granted_at),
    });
    grants::Entity::insert_many(rows)
        .on_conflict(
            sea_orm::sea_query::OnConflict::columns([
                grants::Column::GuildId,
                grants::Column::UserId,
                grants::Column::RoleId,
                grants::Column::TrophyId,
            ])
            .do_nothing()
            .to_owned(),
        )
        .exec_without_returning(db)
        .await?;
    Ok(())
}
