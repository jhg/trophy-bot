//! Persistent observations for role-triggered trophy awards.
use std::collections::HashSet;

use anyhow::Result;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, Set,
    TransactionTrait,
};
use serenity::all::{Context, FullEvent};
use uuid::Uuid;

use crate::bot::{Data, reward_apply};
use crate::entities::{
    role_trophy_observations as observations, role_trophy_rules as rules, user_trophies,
};

/// The first observation of a held role counts as acquisition. A subsequent
/// observation only awards after an observed absence in repeat mode.
pub(crate) fn should_award(previous: Option<(bool, bool)>, present: bool, repeat: bool) -> bool {
    if !present {
        return false;
    }
    match previous {
        None => true,
        Some((false, ever_awarded)) => repeat || !ever_awarded,
        Some((true, _)) => false,
    }
}

pub async fn handle_event(ctx: &Context, event: &FullEvent, data: &Data) -> Result<()> {
    let no_roles = Vec::new();
    let (guild, user, roles, previous) = match event {
        FullEvent::GuildMemberUpdate {
            event,
            old_if_available,
            ..
        } => (
            event.guild_id,
            event.user.id,
            &event.roles,
            old_if_available.as_ref().map(|m| m.roles.as_slice()),
        ),
        FullEvent::GuildMemberAddition { new_member } => (
            new_member.guild_id,
            new_member.user.id,
            &new_member.roles,
            None,
        ),
        FullEvent::GuildMemberRemoval { guild_id, user, .. } => {
            (*guild_id, user.id, &no_roles, None)
        }
        _ => return Ok(()),
    };
    let bot_id = ctx.cache.current_user().id;
    if user == bot_id || user.get() > i64::MAX as u64 {
        return Ok(());
    }
    let guild_id = guild.get() as i64;
    let user_id = user.get() as i64;
    let held: HashSet<i64> = roles.iter().map(|r| r.get() as i64).collect();
    let previously_held: Option<HashSet<i64>> =
        previous.map(|roles| roles.iter().map(|r| r.get() as i64).collect());
    let matching = rules::Entity::find()
        .filter(rules::Column::GuildId.eq(guild_id))
        .all(&data.db)
        .await?;
    if matching.is_empty() {
        return Ok(());
    }
    let observed: HashSet<Uuid> = observations::Entity::find()
        .filter(observations::Column::RuleId.is_in(matching.iter().map(|rule| rule.id)))
        .filter(observations::Column::UserId.eq(user_id))
        .all(&data.db)
        .await?
        .into_iter()
        .map(|row| row.rule_id)
        .collect();
    let mut awarded = false;
    for rule in matching {
        let present = held.contains(&rule.role_id);
        let old = previously_held
            .as_ref()
            .map(|roles| roles.contains(&rule.role_id));
        if !present && !observed.contains(&rule.id) && old != Some(true) {
            continue;
        }
        if observe_ordered(&data.db, &rule, user_id, present, old).await? {
            awarded = true;
        }
    }
    if awarded {
        data.panel_signal.notify(guild_id);
        if let Err(err) = reward_apply::apply_rewards_via(
            &data.db,
            ctx,
            bot_id,
            None,
            guild,
            user,
        )
        .await
        {
            log::error!(
                "reward application after role trophy failed (guild={guild_id}, user={user_id}): {err:#}"
            );
        }
    }
    Ok(())
}

async fn observe_ordered(
    db: &DatabaseConnection,
    rule: &rules::Model,
    user_id: i64,
    present: bool,
    previous: Option<bool>,
) -> Result<bool> {
    if let Some(previous) = previous
        && previous != present
    {
        // Serenity dispatches framework events in independent tasks. If the
        // newer event reaches us first, wait for its predecessor to persist.
        for _ in 0..40 {
            let row = observations::Entity::find()
                .filter(observations::Column::RuleId.eq(rule.id))
                .filter(observations::Column::UserId.eq(user_id))
                .one(db)
                .await?;
            if row.as_ref().is_some_and(|row| row.has_role == previous)
                || (row.is_none() && !previous)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        let row = observations::Entity::find()
            .filter(observations::Column::RuleId.eq(rule.id))
            .filter(observations::Column::UserId.eq(user_id))
            .one(db)
            .await?;
        if row.is_some_and(|row| row.has_role != previous) {
            log::warn!(
                "Skipping out-of-order role observation (guild={}, user={user_id})",
                rule.guild_id
            );
            return Ok(false);
        }
    }
    observe(db, rule, user_id, present).await
}

async fn observe(
    db: &DatabaseConnection,
    rule: &rules::Model,
    user_id: i64,
    present: bool,
) -> Result<bool> {
    // Absence before the first grant needs no persistent row. This keeps
    // storage proportional to actual award recipients rather than all members.
    if !present {
        let prior = observations::Entity::find()
            .filter(observations::Column::RuleId.eq(rule.id))
            .filter(observations::Column::UserId.eq(user_id))
            .one(db)
            .await?;
        if prior.is_none() {
            return Ok(false);
        }
        return observe_existing(db, rule, user_id, false).await;
    }
    let now = chrono::Utc::now().naive_utc();
    let first = observations::ActiveModel {
        rule_id: Set(rule.id),
        user_id: Set(user_id),
        has_role: Set(present),
        ever_awarded: Set(present),
        created_at: Set(now),
        updated_at: Set(now),
    };
    let txn = db.begin().await?;
    if let Err(err) = first.insert(&txn).await {
        txn.rollback().await?;
        if observations::Entity::find()
            .filter(observations::Column::RuleId.eq(rule.id))
            .filter(observations::Column::UserId.eq(user_id))
            .one(db)
            .await?
            .is_none()
        {
            return Err(err.into());
        }
        return observe_existing(db, rule, user_id, present).await;
    }
    if present {
        insert_award(&txn, rule, user_id, now).await?;
    }
    txn.commit().await?;
    Ok(present)
}

async fn observe_existing(
    db: &DatabaseConnection,
    rule: &rules::Model,
    user_id: i64,
    present: bool,
) -> Result<bool> {
    let txn = db.begin().await?;
    let Some(row) = observations::Entity::find()
        .filter(observations::Column::RuleId.eq(rule.id))
        .filter(observations::Column::UserId.eq(user_id))
        .one(&txn)
        .await?
    else {
        txn.rollback().await?;
        return Ok(false);
    };
    if row.has_role == present {
        txn.rollback().await?;
        return Ok(false);
    }
    let award = should_award(
        Some((row.has_role, row.ever_awarded)),
        present,
        rule.repeat,
    );
    let now = chrono::Utc::now().naive_utc();
    let updated = observations::Entity::update_many()
        .col_expr(observations::Column::HasRole, present.into())
        .col_expr(
            observations::Column::EverAwarded,
            (row.ever_awarded || award).into(),
        )
        .col_expr(observations::Column::UpdatedAt, now.into())
        .filter(observations::Column::RuleId.eq(row.rule_id))
        .filter(observations::Column::UserId.eq(row.user_id))
        .filter(observations::Column::HasRole.eq(row.has_role))
        .filter(observations::Column::EverAwarded.eq(row.ever_awarded))
        .exec(&txn)
        .await?;
    if updated.rows_affected == 0 {
        txn.rollback().await?;
        return Ok(false);
    }
    if award {
        insert_award(&txn, rule, user_id, now).await?;
    }
    txn.commit().await?;
    Ok(award)
}

async fn insert_award(
    txn: &sea_orm::DatabaseTransaction,
    rule: &rules::Model,
    user_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<()> {
    user_trophies::ActiveModel {
        id: Set(Uuid::now_v7()),
        guild_id: Set(rule.guild_id),
        user_id: Set(user_id),
        trophy_id: Set(rule.trophy_id),
        awarded_by: Set(None),
        awarded_at: Set(now),
        awarded_at_known: Set(true),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(txn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::should_award;
    use super::*;
    use crate::domain::test_support::{fresh_db, insert_guild, now};
    use crate::entities::trophies;
    #[test]
    fn awards_only_on_first_presence_or_observed_reacquisition() {
        assert!(should_award(None, true, false));
        assert!(!should_award(Some((true, true)), true, true));
        assert!(!should_award(Some((true, true)), false, true));
        assert!(!should_award(Some((false, true)), true, false));
        assert!(should_award(Some((false, true)), true, true));
    }

    #[tokio::test]
    async fn observed_loss_rearms_repeat_but_not_once() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;
        let trophy_id = Uuid::now_v7();
        trophies::ActiveModel {
            id: Set(trophy_id),
            guild_id: Set(1),
            legacy_id: Set(None),
            creator_user_id: Set(None),
            name: Set("Role trophy".into()),
            normalized_name: Set("roletrophy".into()),
            description: Set("d".into()),
            emoji: Set("🏆".into()),
            value: Set(1),
            image: Set(None),
            dedication_user_id: Set(None),
            dedication_text: Set(None),
            details: Set("d".into()),
            signed: Set(false),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(&db)
        .await
        .unwrap();
        for (rule_id, repeat) in [(Uuid::now_v7(), false), (Uuid::now_v7(), true)] {
            let rule = rules::ActiveModel {
                id: Set(rule_id),
                guild_id: Set(1),
                role_id: Set(if repeat { 20 } else { 10 }),
                trophy_id: Set(trophy_id),
                repeat: Set(repeat),
                created_at: Set(now()),
                updated_at: Set(now()),
            }
            .insert(&db)
            .await
            .unwrap();
            let (first, duplicate) = tokio::join!(
                observe(&db, &rule, 7, true),
                observe(&db, &rule, 7, true),
            );
            assert_eq!(u8::from(first.unwrap()) + u8::from(duplicate.unwrap()), 1);
            assert!(!observe(&db, &rule, 7, true).await.unwrap());
            assert!(!observe(&db, &rule, 7, false).await.unwrap());
            assert_eq!(observe(&db, &rule, 7, true).await.unwrap(), repeat);
            if repeat {
                let (reacquired, lost) =
                    tokio::join!(observe_ordered(&db, &rule, 7, true, Some(false)), async {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                        observe_ordered(&db, &rule, 7, false, Some(true)).await
                    });
                assert!(reacquired.unwrap());
                assert!(!lost.unwrap());
            }
        }
        let awards = user_trophies::Entity::find().all(&db).await.unwrap();
        assert_eq!(awards.len(), 4);
    }
}
