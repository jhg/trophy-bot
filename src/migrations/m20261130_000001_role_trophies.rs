use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table("role_trophy_rules")
                    .col(ColumnDef::new("id").uuid().not_null().primary_key())
                    .col(ColumnDef::new("guild_id").big_integer().not_null())
                    .col(ColumnDef::new("role_id").big_integer().not_null())
                    .col(ColumnDef::new("trophy_id").uuid().not_null())
                    .col(ColumnDef::new("repeat").boolean().not_null())
                    .col(ColumnDef::new("created_at").timestamp().not_null())
                    .col(ColumnDef::new("updated_at").timestamp().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_role_trophy_rules_guild")
                            .from("role_trophy_rules", "guild_id")
                            .to("guilds", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_role_trophy_rules_trophy")
                            .from("role_trophy_rules", "trophy_id")
                            .to("trophies", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_role_trophy_rules_unique")
                    .table("role_trophy_rules")
                    .col("guild_id")
                    .col("role_id")
                    .col("trophy_id")
                    .unique()
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table("role_trophy_observations")
                    .col(ColumnDef::new("rule_id").uuid().not_null())
                    .col(ColumnDef::new("user_id").big_integer().not_null())
                    .col(ColumnDef::new("has_role").boolean().not_null())
                    .col(ColumnDef::new("ever_awarded").boolean().not_null())
                    .col(ColumnDef::new("created_at").timestamp().not_null())
                    .col(ColumnDef::new("updated_at").timestamp().not_null())
                    .primary_key(Index::create().col("rule_id").col("user_id"))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_role_trophy_observations_rule")
                            .from("role_trophy_observations", "rule_id")
                            .to("role_trophy_rules", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("role_trophy_observations").to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table("role_trophy_rules").to_owned())
            .await
    }
}
