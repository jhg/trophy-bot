use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        change_limits(manager, 50, 150, 4000, 100, 50, 1000).await?;
        manager
            .alter_table(
                Table::alter()
                    .table("user_trophies")
                    .add_column(
                        ColumnDef::new("awarded_at_known")
                            .boolean()
                            .not_null()
                            .default(false),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .exec_stmt(
                Query::update()
                    .table("user_trophies")
                    .value("awarded_at_known", true)
                    .and_where(Expr::col("awarded_by").is_not_null())
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table("user_trophies")
                    .drop_column("awarded_at_known")
                    .to_owned(),
            )
            .await?;
        change_limits(manager, 32, 64, 128, 64, 32, 300).await
    }
}

async fn change_limits(
    manager: &SchemaManager<'_>,
    name: u32,
    normalized_name: u32,
    description: u32,
    emoji: u32,
    dedication: u32,
    details: u32,
) -> Result<(), DbErr> {
    // SQLite does not enforce VARCHAR lengths or support MODIFY COLUMN.
    // PostgreSQL enforces the declared length, so it must be altered.
    if manager.get_database_backend() == sea_orm::DbBackend::Postgres {
        manager
            .alter_table(
                Table::alter()
                    .table("trophies")
                    .modify_column(ColumnDef::new("name").string_len(name).not_null())
                    .modify_column(
                        ColumnDef::new("normalized_name")
                            .string_len(normalized_name)
                            .not_null(),
                    )
                    .modify_column(
                        ColumnDef::new("description")
                            .string_len(description)
                            .not_null(),
                    )
                    .modify_column(ColumnDef::new("emoji").string_len(emoji).not_null())
                    .modify_column(
                        ColumnDef::new("dedication_text")
                            .string_len(dedication)
                            .null(),
                    )
                    .modify_column(ColumnDef::new("details").string_len(details).not_null())
                    .to_owned(),
            )
            .await?;
    }
    Ok(())
}
