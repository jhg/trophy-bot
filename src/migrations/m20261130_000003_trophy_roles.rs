use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table("trophy_role_rules")
                    .col(ColumnDef::new("id").uuid().not_null().primary_key())
                    .col(ColumnDef::new("guild_id").big_integer().not_null())
                    .col(ColumnDef::new("trophy_id").uuid().not_null())
                    .col(ColumnDef::new("role_id").big_integer().not_null())
                    .col(ColumnDef::new("created_at").timestamp().not_null())
                    .col(ColumnDef::new("updated_at").timestamp().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_trophy_role_rules_guild")
                            .from("trophy_role_rules", "guild_id")
                            .to("guilds", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_trophy_role_rules_trophy")
                            .from("trophy_role_rules", "trophy_id")
                            .to("trophies", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_trophy_role_rules_unique")
                    .table("trophy_role_rules")
                    .col("guild_id")
                    .col("trophy_id")
                    .col("role_id")
                    .unique()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_trophy_role_rules_guild_role")
                    .table("trophy_role_rules")
                    .col("guild_id")
                    .col("role_id")
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table("trophy_role_grants")
                    .col(ColumnDef::new("guild_id").big_integer().not_null())
                    .col(ColumnDef::new("user_id").big_integer().not_null())
                    .col(ColumnDef::new("role_id").big_integer().not_null())
                    .col(ColumnDef::new("trophy_id").uuid().not_null())
                    .col(ColumnDef::new("granted_at").timestamp().not_null())
                    .primary_key(
                        Index::create()
                            .col("guild_id")
                            .col("user_id")
                            .col("role_id")
                            .col("trophy_id"),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_trophy_role_grants_guild")
                            .from("trophy_role_grants", "guild_id")
                            .to("guilds", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table("role_trophy_observations")
                    .add_column(
                        ColumnDef::new("trophy_grant")
                            .boolean()
                            .not_null()
                            .default(false),
                    )
                    .to_owned(),
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("trophy_role_grants").to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table("trophy_role_rules").to_owned())
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table("role_trophy_observations")
                    .drop_column("trophy_grant")
                    .to_owned(),
            )
            .await
    }
}
