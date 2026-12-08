use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table("role_trophies")
                    .col(ColumnDef::new("id").uuid().not_null().primary_key())
                    .col(ColumnDef::new("guild_id").big_integer().not_null())
                    .col(ColumnDef::new("role_id").big_integer().not_null())
                    .col(ColumnDef::new("trophy_id").uuid().not_null())
                    .col(ColumnDef::new("awarded_by").big_integer())
                    .col(ColumnDef::new("awarded_at").timestamp().not_null())
                    .col(ColumnDef::new("created_at").timestamp().not_null())
                    .col(ColumnDef::new("updated_at").timestamp().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_role_trophies_guild")
                            .from("role_trophies", "guild_id")
                            .to("guilds", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_role_trophies_trophy")
                            .from("role_trophies", "trophy_id")
                            .to("trophies", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_role_trophies_guild_role")
                    .table("role_trophies")
                    .col("guild_id")
                    .col("role_id")
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_role_trophies_trophy")
                    .table("role_trophies")
                    .col("trophy_id")
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_role_trophies_revoke_order")
                    .table("role_trophies")
                    .col("guild_id")
                    .col("role_id")
                    .col("trophy_id")
                    .col("awarded_at")
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("role_trophies").to_owned())
            .await
    }
}
