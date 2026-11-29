//! Serialize rule creation per guild across bot processes.

use sea_orm::sea_query::{LockType, OnConflict};
use sea_orm::{
    ColumnTrait, DatabaseConnection, DatabaseTransaction, DbBackend, EntityTrait, IsolationLevel,
    QueryFilter, QuerySelect, Set, SqliteTransactionMode, TransactionOptions, TransactionTrait,
};

use crate::entities::guilds;

pub(crate) async fn begin(
    db: &DatabaseConnection,
    guild_id: i64,
    register_guild: bool,
) -> anyhow::Result<DatabaseTransaction> {
    let backend = db.get_database_backend();
    let txn = db
        .begin_with_options(TransactionOptions {
            isolation_level: (backend == DbBackend::Postgres)
                .then_some(IsolationLevel::ReadCommitted),
            sqlite_transaction_mode: (backend == DbBackend::Sqlite)
                .then_some(SqliteTransactionMode::Immediate),
            ..Default::default()
        })
        .await?;

    if register_guild {
        let now = chrono::Utc::now().naive_utc();
        guilds::Entity::insert(guilds::ActiveModel {
            id: Set(guild_id),
            is_safe: Set(false),
            created_at: Set(now),
            updated_at: Set(now),
        })
        .on_conflict(
            OnConflict::column(guilds::Column::Id)
                .do_nothing()
                .to_owned(),
        )
        .exec_without_returning(&txn)
        .await?;
    }

    if backend == DbBackend::Postgres {
        // A non-key row lock allows FK checks while serializing both rule writers.
        guilds::Entity::find()
            .filter(guilds::Column::Id.eq(guild_id))
            .lock(LockType::NoKeyUpdate)
            .one(&txn)
            .await?
            .ok_or_else(|| anyhow::anyhow!("guild row disappeared before rule lock"))?;
    }

    Ok(txn)
}
