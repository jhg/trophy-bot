use crate::cli::Cli;
use anyhow::Context as _;
use clap::Subcommand;
use sea_orm::{ConnectOptions, Database};
use sea_orm_migration::prelude::*;

mod m20260708_000001_initial_schema;
mod m20261130_000001_role_trophies;
mod m20261130_000002_trophy_metadata;
mod m20261130_000003_trophy_roles;
mod m20261208_000001_award_trophies_to_roles;
mod m20261208_000002_leaderboard_panel_kind;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20260708_000001_initial_schema::Migration),
            Box::new(m20261130_000001_role_trophies::Migration),
            Box::new(m20261130_000002_trophy_metadata::Migration),
            Box::new(m20261130_000003_trophy_roles::Migration),
            Box::new(m20261208_000001_award_trophies_to_roles::Migration),
            Box::new(m20261208_000002_leaderboard_panel_kind::Migration),
        ]
    }
}

pub async fn cli(cli: Cli) -> anyhow::Result<()> {
    let url = cli.database_url;

    let connect_options = ConnectOptions::new(url).sqlx_logging(cli.debug).to_owned();

    let db = Database::connect(connect_options)
        .await
        .context("connect database")?;

    if let Some(MigrateSubcommands::Import {
        legacy_db,
        images_dir,
        report,
    }) = &cli.command
    {
        return crate::import::run(&db, legacy_db, images_dir, report).await;
    }

    run_schema_command(&db, cli.command).await
}

/// Runs a schema migration subcommand. Errors are logged and **propagated**
/// so the process exits non-zero on a failed migration — a cutover script
/// chaining `trophy-bot up && trophy-bot import` must stop at the failed `up`
/// instead of importing into a broken schema.
async fn run_schema_command(
    db: &sea_orm::DatabaseConnection,
    command: Option<MigrateSubcommands>,
) -> anyhow::Result<()> {
    let result = match command {
        Some(MigrateSubcommands::Fresh) => Migrator::fresh(db).await,
        Some(MigrateSubcommands::Refresh) => Migrator::refresh(db).await,
        Some(MigrateSubcommands::Reset) => Migrator::reset(db).await,
        Some(MigrateSubcommands::Status) => Migrator::status(db).await,
        Some(MigrateSubcommands::Up { num }) => Migrator::up(db, num).await,
        Some(MigrateSubcommands::Down { num }) => Migrator::down(db, Some(num)).await,
        Some(MigrateSubcommands::Import { .. }) => unreachable!("handled by cli()"),
        Some(MigrateSubcommands::Smoke) => unreachable!("routed to crate::smoke in main"),
        Some(MigrateSubcommands::Backup { .. } | MigrateSubcommands::Restore { .. }) => {
            unreachable!("routed to crate::backup in main")
        }
        None => Migrator::up(db, None).await,
    };

    if let Err(err) = &result {
        log::error!("{}", err);
    }

    Ok(result?)
}

#[derive(Subcommand, PartialEq, Eq, Debug)]
pub enum MigrateSubcommands {
    #[command(about = "Create a portable full backup (database, referenced images, .env)")]
    Backup {
        #[arg(help = "Output .tar.zst path")]
        output: String,
    },
    #[command(about = "Restore a portable full backup")]
    Restore {
        #[arg(help = "Input .tar.zst path")]
        archive: String,
        #[arg(long, help = "Clear existing database data and images first")]
        replace: bool,
        #[arg(
            long,
            conflicts_with = "use_backup_database_url",
            help = "Keep the current .env unchanged"
        )]
        keep_env: bool,
        #[arg(long, help = "Use DATABASE_URL from the archived .env")]
        use_backup_database_url: bool,
    },
    #[command(
        about = "Drop all tables from the database, then reapply all migrations",
        display_order = 30
    )]
    Fresh,
    #[command(
        about = "Rollback all applied migrations, then reapply all migrations",
        display_order = 40
    )]
    Refresh,
    #[command(about = "Rollback all applied migrations", display_order = 50)]
    Reset,
    #[command(about = "Check the status of all migrations", display_order = 60)]
    Status,
    #[command(about = "Apply pending migrations", display_order = 70)]
    Up {
        #[arg(short, long, help = "Number of pending migrations to apply")]
        num: Option<u32>,
    },
    #[command(
        about = "Import legacy quick.db data into the normalized schema",
        display_order = 100
    )]
    Import {
        #[arg(
            long,
            default_value = "./json.sqlite",
            help = "Path to the legacy quick.db SQLite file"
        )]
        legacy_db: String,
        #[arg(
            long,
            default_value = "./images",
            help = "Directory containing legacy images; the running bot must use these files afterward"
        )]
        images_dir: String,
        #[arg(
            long,
            default_value = "./import-report.json",
            help = "Path for the JSON import report"
        )]
        report: String,
    },
    #[command(
        about = "Run the end-to-end smoke flow against the test guild on a disposable smoke.sqlite",
        display_order = 110
    )]
    Smoke,
    #[command(about = "Rollback applied migrations", display_order = 80)]
    Down {
        #[arg(
            short,
            long,
            default_value = "1",
            help = "Number of applied migrations to be rolled back",
            display_order = 90
        )]
        num: u32,
    },
}

#[cfg(test)]
mod tests {
    //! Unit tests: `Migrator::fresh` on an in-memory SQLite database, then
    //! one insert+read round-trip per entity to prove the entities match the DDL,
    //! plus the schema.md guarantees: ADR 0005 normalized-name uniqueness, absence
    //! of a unique constraint on `(user_id, trophy_id)` (duplicates required),
    //! CHECK constraints, FK `ON DELETE CASCADE`, and `down()` rollback.

    use sea_orm::{
        ActiveModelTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection,
        EntityTrait, NotSet, Set,
    };
    use sea_orm_migration::MigratorTrait;
    use uuid::Uuid;

    use crate::domain::test_support::{fresh_db, now};
    use crate::entities::{
        bot_stats, guild_settings, guilds, leaderboard_panels, role_rewards, role_trophies,
        role_trophy_observations, role_trophy_rules, trophies, user_trophies,
    };
    use crate::migrations::{MigrateSubcommands, Migrator, run_schema_command};

    async fn insert_guild(db: &DatabaseConnection, id: i64) -> guilds::Model {
        guilds::ActiveModel {
            id: Set(id),
            is_safe: Set(true),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(db)
        .await
        .expect("insert guild")
    }

    #[tokio::test]
    async fn upgrade_marks_only_identifiable_old_award_dates_as_known() {
        let mut options = ConnectOptions::new("sqlite::memory:");
        options.max_connections(1).sqlx_logging(false);
        let db = Database::connect(options).await.unwrap();
        Migrator::up(&db, Some(2)).await.unwrap();
        insert_guild(&db, 1).await;
        let trophy = trophy_active_model(1, "Gold", "gold")
            .insert(&db)
            .await
            .unwrap();

        let insert_old_award = |awarded_by| user_trophies::ActiveModel {
            id: Set(Uuid::now_v7()),
            guild_id: Set(1),
            user_id: Set(2),
            trophy_id: Set(trophy.id),
            awarded_by: Set(awarded_by),
            awarded_at: Set(now()),
            awarded_at_known: NotSet,
            created_at: Set(now()),
            updated_at: Set(now()),
        };
        let manual = insert_old_award(Some(3));
        let unknown = insert_old_award(None);
        let manual_id = *manual.id.as_ref();
        let unknown_id = *unknown.id.as_ref();
        for award in [manual, unknown] {
            user_trophies::Entity::insert(award)
                .exec_without_returning(&db)
                .await
                .unwrap();
        }

        Migrator::up(&db, None).await.unwrap();
        assert!(
            user_trophies::Entity::find_by_id(manual_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .awarded_at_known
        );
        assert!(
            !user_trophies::Entity::find_by_id(unknown_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .awarded_at_known
        );
    }

    #[tokio::test]
    async fn panel_kind_migration_preserves_existing_panels_as_user_boards() {
        let mut options = ConnectOptions::new("sqlite::memory:");
        options.max_connections(1).sqlx_logging(false);
        let db = Database::connect(options).await.unwrap();
        Migrator::up(&db, Some(5)).await.unwrap();
        insert_guild(&db, 1).await;
        db.execute_unprepared("INSERT INTO leaderboard_panels (guild_id, channel_id, message_id, created_at, updated_at) VALUES (1, 2, 3, '2026-01-01 00:00:00', '2026-01-01 00:00:00')").await.unwrap();

        Migrator::up(&db, Some(1)).await.unwrap();
        let panel = leaderboard_panels::Entity::find_by_id(1)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (panel.channel_id, panel.message_id, panel.kind.as_str()),
            (2, 3, "users")
        );
        let mut old_backup_row = serde_json::to_value(panel).unwrap();
        old_backup_row.as_object_mut().unwrap().remove("kind");
        let restored: leaderboard_panels::Model = serde_json::from_value(old_backup_row).unwrap();
        assert_eq!(
            restored.kind, "users",
            "backup rows predating panel kinds retain their default"
        );
    }

    #[tokio::test]
    async fn new_trophy_role_migration_preserves_old_observations() {
        let mut options = ConnectOptions::new("sqlite::memory:");
        options.max_connections(1).sqlx_logging(false);
        let db = Database::connect(options).await.unwrap();
        Migrator::up(&db, Some(2)).await.unwrap();
        insert_guild(&db, 1).await;
        let trophy = trophy_active_model(1, "Role grant", "rolegrant")
            .insert(&db)
            .await
            .unwrap();
        let rule = role_trophy_rules::ActiveModel {
            id: Set(Uuid::now_v7()),
            guild_id: Set(1),
            role_id: Set(10),
            trophy_id: Set(trophy.id),
            repeat: Set(false),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(&db)
        .await
        .unwrap();
        // Insert using only columns present before migration 000003. The current
        // entity includes `trophy_grant`, which does not exist in schema v2.
        let created_at = now();
        let updated_at = now();
        db.execute_unprepared(&format!(
            "INSERT INTO role_trophy_observations (rule_id, user_id, has_role, ever_awarded, created_at, updated_at) SELECT id, 7, 1, 1, '{}', '{}' FROM role_trophy_rules LIMIT 1",
            created_at, updated_at
        ))
        .await
        .unwrap();

        Migrator::up(&db, None).await.unwrap();

        let observation = role_trophy_observations::Entity::find_by_id((rule.id, 7))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(observation.has_role);
        assert!(observation.ever_awarded);
        assert!(!observation.trophy_grant);
    }

    fn trophy_active_model(
        guild_id: i64,
        name: &str,
        normalized_name: &str,
    ) -> trophies::ActiveModel {
        trophies::ActiveModel {
            id: Set(Uuid::now_v7()),
            guild_id: Set(guild_id),
            legacy_id: Set(Some("1".to_string())),
            creator_user_id: Set(None),
            name: Set(name.to_string()),
            normalized_name: Set(normalized_name.to_string()),
            description: Set("A trophy".to_string()),
            emoji: Set("🏆".to_string()),
            value: Set(10),
            image: Set(None),
            dedication_user_id: Set(None),
            dedication_text: Set(Some("For you".to_string())),
            details: Set("No details provided.".to_string()),
            signed: Set(false),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
    }

    #[tokio::test]
    async fn fresh_creates_schema_and_entities_round_trip() {
        let db = fresh_db().await;

        // guilds
        let guild = insert_guild(&db, 985_439_832_388_042_822).await;
        let found = guilds::Entity::find_by_id(guild.id)
            .one(&db)
            .await
            .expect("query guild")
            .expect("guild exists");
        assert_eq!(found.id, 985_439_832_388_042_822);
        assert!(found.is_safe);

        // trophies
        let trophy = trophy_active_model(guild.id, "Golden Medal", "goldenmedal")
            .insert(&db)
            .await
            .expect("insert trophy");
        let found = trophies::Entity::find_by_id(trophy.id)
            .one(&db)
            .await
            .expect("query trophy")
            .expect("trophy exists");
        assert_eq!(found.name, "Golden Medal");
        assert_eq!(found.normalized_name, "goldenmedal");
        assert_eq!(found.legacy_id.as_deref(), Some("1"));
        assert_eq!(found.creator_user_id, None);
        assert_eq!(found.emoji, "🏆");
        assert_eq!(found.value, 10);
        assert_eq!(found.dedication_text.as_deref(), Some("For you"));
        assert!(!found.signed);

        // user_trophies
        let award = user_trophies::ActiveModel {
            id: Set(Uuid::now_v7()),
            guild_id: Set(guild.id),
            user_id: Set(111_222_333_444_555_666),
            trophy_id: Set(trophy.id),
            awarded_by: Set(None),
            awarded_at: Set(now()),
            awarded_at_known: Set(true),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(&db)
        .await
        .expect("insert user trophy");
        let found = user_trophies::Entity::find_by_id(award.id)
            .one(&db)
            .await
            .expect("query user trophy")
            .expect("award exists");
        assert_eq!(found.user_id, 111_222_333_444_555_666);
        assert_eq!(found.trophy_id, trophy.id);
        assert_eq!(found.awarded_by, None);

        let role_award = role_award_active_model(guild.id, 987_654_321, trophy.id)
            .insert(&db)
            .await
            .expect("insert role trophy");
        let found = role_trophies::Entity::find_by_id(role_award.id)
            .one(&db)
            .await
            .expect("query role trophy")
            .expect("role award exists");
        assert_eq!(found.role_id, 987_654_321);
        assert_eq!(found.trophy_id, trophy.id);
        assert_eq!(found.awarded_by, None);

        // guild_settings
        guild_settings::ActiveModel {
            guild_id: Set(guild.id),
            dedication_display: Set(Some(2)),
            stack_roles: Set(None),
            hide_unused_trophies: Set(None),
            hide_quit_users: Set(Some(0)),
            leaderboard_format: Set(Some(3)),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(&db)
        .await
        .expect("insert guild settings");
        let found = guild_settings::Entity::find_by_id(guild.id)
            .one(&db)
            .await
            .expect("query settings")
            .expect("settings exist");
        assert_eq!(found.dedication_display, Some(2));
        assert_eq!(found.stack_roles, None);
        assert_eq!(found.leaderboard_format, Some(3));

        // role_rewards
        let reward = role_rewards::ActiveModel {
            id: Set(Uuid::now_v7()),
            guild_id: Set(guild.id),
            role_id: Set(777_888_999_000_111_222),
            requirement: Set(50),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(&db)
        .await
        .expect("insert role reward");
        let found = role_rewards::Entity::find_by_id(reward.id)
            .one(&db)
            .await
            .expect("query role reward")
            .expect("reward exists");
        assert_eq!(found.role_id, 777_888_999_000_111_222);
        assert_eq!(found.requirement, 50);

        // leaderboard_panels
        leaderboard_panels::ActiveModel {
            guild_id: Set(guild.id),
            channel_id: Set(631_540_341_148_876_802),
            message_id: Set(985_219_082_662_064_178),
            kind: Set("users".to_owned()),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(&db)
        .await
        .expect("insert panel");
        let found = leaderboard_panels::Entity::find_by_id(guild.id)
            .one(&db)
            .await
            .expect("query panel")
            .expect("panel exists");
        assert_eq!(found.channel_id, 631_540_341_148_876_802);
        assert_eq!(found.message_id, 985_219_082_662_064_178);

        // bot_stats (auto-increment integer PK)
        let stat = bot_stats::ActiveModel {
            id: NotSet,
            name: Set("award".to_string()),
            total: Set(41_240),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(&db)
        .await
        .expect("insert bot stat");
        let found = bot_stats::Entity::find_by_id(stat.id)
            .one(&db)
            .await
            .expect("query bot stat")
            .expect("stat exists");
        assert_eq!(found.name, "award");
        assert_eq!(found.total, 41_240);
    }

    #[tokio::test]
    async fn normalized_name_unique_within_guild_but_not_across_guilds() {
        let db = fresh_db().await;
        let guild_a = insert_guild(&db, 1).await;
        let guild_b = insert_guild(&db, 2).await;

        trophy_active_model(guild_a.id, "Do You Smell Barbecue?", "doyousmellbarbecue")
            .insert(&db)
            .await
            .expect("first trophy inserts");

        // Same normalized name, same guild → rejected by UNIQUE(guild_id, normalized_name).
        let duplicate =
            trophy_active_model(guild_a.id, "do you smell barbecue", "doyousmellbarbecue")
                .insert(&db)
                .await;
        assert!(
            duplicate.is_err(),
            "duplicate normalized name within a guild must be rejected"
        );

        // Same normalized name, different guild → allowed.
        trophy_active_model(guild_b.id, "Do You Smell Barbecue?", "doyousmellbarbecue")
            .insert(&db)
            .await
            .expect("same name in another guild is allowed");
    }

    fn award_active_model(
        guild_id: i64,
        user_id: i64,
        trophy_id: Uuid,
    ) -> user_trophies::ActiveModel {
        user_trophies::ActiveModel {
            id: Set(Uuid::now_v7()),
            guild_id: Set(guild_id),
            user_id: Set(user_id),
            trophy_id: Set(trophy_id),
            awarded_by: Set(None),
            awarded_at: Set(now()),
            awarded_at_known: Set(true),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
    }

    fn role_award_active_model(
        guild_id: i64,
        role_id: i64,
        trophy_id: Uuid,
    ) -> role_trophies::ActiveModel {
        role_trophies::ActiveModel {
            id: Set(Uuid::now_v7()),
            guild_id: Set(guild_id),
            role_id: Set(role_id),
            trophy_id: Set(trophy_id),
            awarded_by: Set(None),
            awarded_at: Set(now()),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
    }

    /// Anti-regression for the schema.md / ADR 0002 requirement: **NO** unique
    /// constraint on `(user_id, trophy_id)` — awarding the same trophy to the same
    /// user multiple times must be accepted (F1 multi-award functionality).
    #[tokio::test]
    async fn duplicate_user_trophy_awards_are_accepted() {
        let db = fresh_db().await;
        let guild = insert_guild(&db, 1).await;
        let trophy = trophy_active_model(guild.id, "Repeatable", "repeatable")
            .insert(&db)
            .await
            .expect("insert trophy");

        let user_id = 42;
        for i in 1..=3 {
            award_active_model(guild.id, user_id, trophy.id)
                .insert(&db)
                .await
                .unwrap_or_else(|e| {
                    panic!("award #{i} of the same (user_id, trophy_id) must be accepted: {e}")
                });
        }

        let count = user_trophies::Entity::find()
            .all(&db)
            .await
            .expect("query awards")
            .len();
        assert_eq!(count, 3, "all duplicate awards must be stored as rows");
    }

    #[tokio::test]
    async fn duplicate_role_trophy_awards_are_accepted() {
        let db = fresh_db().await;
        let guild = insert_guild(&db, 1).await;
        let trophy = trophy_active_model(guild.id, "Repeatable role", "repeatablerole")
            .insert(&db)
            .await
            .expect("insert trophy");

        for i in 1..=3 {
            role_award_active_model(guild.id, 42, trophy.id)
                .insert(&db)
                .await
                .unwrap_or_else(|e| {
                    panic!("role award #{i} of the same (role_id, trophy_id) must be accepted: {e}")
                });
        }

        assert_eq!(
            role_trophies::Entity::find().all(&db).await.unwrap().len(),
            3
        );
    }

    #[tokio::test]
    async fn trophy_value_check_constraint_enforces_range() {
        let db = fresh_db().await;
        let guild = insert_guild(&db, 1).await;

        // Boundaries are inclusive (schema.md: CHECK −999999..999999).
        for (value, name) in [(-999_999, "min"), (999_999, "max")] {
            let mut trophy = trophy_active_model(guild.id, name, name);
            trophy.value = Set(value);
            trophy
                .insert(&db)
                .await
                .unwrap_or_else(|e| panic!("boundary value {value} must be accepted: {e}"));
        }

        for (value, name) in [(-1_000_000, "toolow"), (1_000_000, "toohigh")] {
            let mut trophy = trophy_active_model(guild.id, name, name);
            trophy.value = Set(value);
            assert!(
                trophy.insert(&db).await.is_err(),
                "out-of-range value {value} must be rejected by the CHECK constraint"
            );
        }
    }

    #[tokio::test]
    async fn role_reward_requirement_check_constraint_enforces_minimum() {
        let db = fresh_db().await;
        let guild = insert_guild(&db, 1).await;

        let reward = |role_id: i64, requirement: i32| role_rewards::ActiveModel {
            id: Set(Uuid::now_v7()),
            guild_id: Set(guild.id),
            role_id: Set(role_id),
            requirement: Set(requirement),
            created_at: Set(now()),
            updated_at: Set(now()),
        };

        reward(1, 1)
            .insert(&db)
            .await
            .expect("requirement = 1 (minimum) must be accepted");
        for requirement in [0, -5] {
            assert!(
                reward(2, requirement).insert(&db).await.is_err(),
                "requirement {requirement} must be rejected by CHECK (requirement >= 1)"
            );
        }
    }

    /// One mutation applied to a baseline settings model in the CHECK-range test.
    type SettingsMutation = fn(&mut guild_settings::ActiveModel);

    #[tokio::test]
    async fn guild_settings_check_constraints_enforce_ranges() {
        let db = fresh_db().await;
        let guild = insert_guild(&db, 1).await;

        let settings = || guild_settings::ActiveModel {
            guild_id: Set(guild.id),
            dedication_display: Set(None),
            stack_roles: Set(None),
            hide_unused_trophies: Set(None),
            hide_quit_users: Set(None),
            leaderboard_format: Set(None),
            created_at: Set(now()),
            updated_at: Set(now()),
        };

        // One out-of-range probe per column (max + 1); each must be rejected.
        let out_of_range: [(&str, SettingsMutation); 6] = [
            ("dedication_display = 3", |m| {
                m.dedication_display = Set(Some(3))
            }),
            ("stack_roles = 2", |m| m.stack_roles = Set(Some(2))),
            ("hide_unused_trophies = 2", |m| {
                m.hide_unused_trophies = Set(Some(2))
            }),
            ("hide_quit_users = 2", |m| m.hide_quit_users = Set(Some(2))),
            ("leaderboard_format = 4", |m| {
                m.leaderboard_format = Set(Some(4))
            }),
            ("dedication_display = -1", |m| {
                m.dedication_display = Set(Some(-1))
            }),
        ];
        for (label, mutate) in out_of_range {
            let mut model = settings();
            mutate(&mut model);
            assert!(
                model.insert(&db).await.is_err(),
                "{label} must be rejected by its CHECK constraint"
            );
        }

        // All columns at their maximum valid value are accepted.
        let mut model = settings();
        model.dedication_display = Set(Some(2));
        model.stack_roles = Set(Some(1));
        model.hide_unused_trophies = Set(Some(1));
        model.hide_quit_users = Set(Some(1));
        model.leaderboard_format = Set(Some(3));
        model
            .insert(&db)
            .await
            .expect("maximum valid values must be accepted");
    }

    #[tokio::test]
    async fn deleting_a_guild_cascades_to_all_child_tables() {
        let db = fresh_db().await;
        let guild = insert_guild(&db, 1).await;
        let survivor = insert_guild(&db, 2).await;

        let trophy = trophy_active_model(guild.id, "Doomed", "doomed")
            .insert(&db)
            .await
            .expect("insert trophy");
        award_active_model(guild.id, 42, trophy.id)
            .insert(&db)
            .await
            .expect("insert award");
        role_award_active_model(guild.id, 7, trophy.id)
            .insert(&db)
            .await
            .expect("insert role award");
        guild_settings::ActiveModel {
            guild_id: Set(guild.id),
            dedication_display: Set(Some(2)),
            stack_roles: Set(None),
            hide_unused_trophies: Set(None),
            hide_quit_users: Set(None),
            leaderboard_format: Set(None),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(&db)
        .await
        .expect("insert settings");
        role_rewards::ActiveModel {
            id: Set(Uuid::now_v7()),
            guild_id: Set(guild.id),
            role_id: Set(7),
            requirement: Set(10),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(&db)
        .await
        .expect("insert reward");
        leaderboard_panels::ActiveModel {
            guild_id: Set(guild.id),
            channel_id: Set(1),
            message_id: Set(2),
            kind: Set("users".to_owned()),
            created_at: Set(now()),
            updated_at: Set(now()),
        }
        .insert(&db)
        .await
        .expect("insert panel");

        let survivor_trophy = trophy_active_model(survivor.id, "Safe", "safe")
            .insert(&db)
            .await
            .expect("insert survivor trophy");

        guilds::Entity::delete_by_id(guild.id)
            .exec(&db)
            .await
            .expect("delete guild");

        assert!(
            trophies::Entity::find_by_id(trophy.id)
                .one(&db)
                .await
                .expect("query trophies")
                .is_none()
        );
        assert!(
            user_trophies::Entity::find()
                .all(&db)
                .await
                .expect("query awards")
                .is_empty()
        );
        assert!(
            role_trophies::Entity::find()
                .all(&db)
                .await
                .expect("query role awards")
                .is_empty()
        );
        assert!(
            guild_settings::Entity::find_by_id(guild.id)
                .one(&db)
                .await
                .expect("query settings")
                .is_none()
        );
        assert!(
            role_rewards::Entity::find()
                .all(&db)
                .await
                .expect("query rewards")
                .is_empty()
        );
        assert!(
            leaderboard_panels::Entity::find_by_id(guild.id)
                .one(&db)
                .await
                .expect("query panels")
                .is_none()
        );

        // Unrelated guild's data is untouched.
        assert!(
            trophies::Entity::find_by_id(survivor_trophy.id)
                .one(&db)
                .await
                .expect("query survivor trophy")
                .is_some()
        );
    }

    #[tokio::test]
    async fn deleting_a_trophy_cascades_to_its_awards_only() {
        let db = fresh_db().await;
        let guild = insert_guild(&db, 1).await;

        let doomed = trophy_active_model(guild.id, "Doomed", "doomed")
            .insert(&db)
            .await
            .expect("insert doomed trophy");
        let kept = trophy_active_model(guild.id, "Kept", "kept")
            .insert(&db)
            .await
            .expect("insert kept trophy");
        award_active_model(guild.id, 42, doomed.id)
            .insert(&db)
            .await
            .expect("award doomed");
        role_award_active_model(guild.id, 7, doomed.id)
            .insert(&db)
            .await
            .expect("role award doomed");
        let kept_award = award_active_model(guild.id, 42, kept.id)
            .insert(&db)
            .await
            .expect("award kept");
        let kept_role_award = role_award_active_model(guild.id, 7, kept.id)
            .insert(&db)
            .await
            .expect("role award kept");

        trophies::Entity::delete_by_id(doomed.id)
            .exec(&db)
            .await
            .expect("delete trophy");

        let remaining = user_trophies::Entity::find()
            .all(&db)
            .await
            .expect("query awards");
        assert_eq!(remaining.len(), 1, "only the doomed trophy's award is gone");
        assert_eq!(remaining[0].id, kept_award.id);

        let remaining_roles = role_trophies::Entity::find()
            .all(&db)
            .await
            .expect("query role awards");
        assert_eq!(
            remaining_roles.len(),
            1,
            "only the doomed trophy's role award is gone"
        );
        assert_eq!(remaining_roles[0].id, kept_role_award.id);

        // Guild itself is untouched.
        assert!(
            guilds::Entity::find_by_id(guild.id)
                .one(&db)
                .await
                .expect("query guild")
                .is_some()
        );
    }

    #[tokio::test]
    async fn migration_down_drops_all_tables_and_up_reapplies() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await;

        // Roll everything back: schema must be gone.
        Migrator::down(&db, None)
            .await
            .expect("rollback migrations");
        let applied = Migrator::get_applied_migrations(&db)
            .await
            .expect("read applied migrations");
        assert!(applied.is_empty(), "no migration may remain applied");
        assert!(
            guilds::Entity::find().all(&db).await.is_err(),
            "guilds table must be dropped by down()"
        );

        // Re-apply on the same connection (refresh path): schema comes back empty.
        Migrator::up(&db, None).await.expect("reapply migrations");
        assert!(
            guilds::Entity::find()
                .all(&db)
                .await
                .expect("guilds table exists again")
                .is_empty()
        );
        insert_guild(&db, 1).await;
    }

    /// Fix for the ops-correctness finding: schema subcommands must **propagate**
    /// migration failures (non-zero exit) instead of logging and returning Ok, so
    /// a cutover script chained with `&&` stops at the failed `up` rather than
    /// proceeding to `import` against a broken schema.
    #[tokio::test]
    async fn run_schema_command_propagates_migration_failure() {
        let mut options = ConnectOptions::new("sqlite::memory:");
        options.max_connections(1).sqlx_logging(false);
        let db = Database::connect(options)
            .await
            .expect("connect to in-memory sqlite");

        // Sabotage: a pre-existing, unrecorded `guilds` table makes the initial
        // migration's CREATE TABLE fail.
        db.execute_unprepared("CREATE TABLE guilds (bogus INTEGER)")
            .await
            .expect("create conflicting table");

        for command in [
            Some(MigrateSubcommands::Up { num: None }),
            None, // bare invocation defaults to `up`
            Some(MigrateSubcommands::Refresh),
        ] {
            let label = format!("{command:?}");
            let result = run_schema_command(&db, command).await;
            assert!(
                result.is_err(),
                "{label} must return Err on a failed migration (exit non-zero), got Ok"
            );
        }
    }

    /// Successful schema subcommands still return Ok.
    #[tokio::test]
    async fn run_schema_command_returns_ok_on_success() {
        let mut options = ConnectOptions::new("sqlite::memory:");
        options.max_connections(1).sqlx_logging(false);
        let db = Database::connect(options)
            .await
            .expect("connect to in-memory sqlite");

        for command in [
            Some(MigrateSubcommands::Fresh),
            Some(MigrateSubcommands::Status),
            Some(MigrateSubcommands::Down { num: 1 }),
            Some(MigrateSubcommands::Up { num: None }),
            Some(MigrateSubcommands::Refresh),
            Some(MigrateSubcommands::Reset),
            None, // bare invocation defaults to `up`
        ] {
            let label = format!("{command:?}");
            run_schema_command(&db, command)
                .await
                .unwrap_or_else(|e| panic!("{label} must succeed: {e}"));
        }

        // The final bare invocation applied the schema.
        assert!(
            guilds::Entity::find()
                .all(&db)
                .await
                .expect("guilds table exists")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn migration_reports_applied_status() {
        let db = fresh_db().await;
        let pending = Migrator::get_pending_migrations(&db)
            .await
            .expect("read pending migrations");
        assert!(pending.is_empty(), "all migrations must be applied");
        let applied = Migrator::get_applied_migrations(&db)
            .await
            .expect("read applied migrations");
        assert_eq!(applied.len(), Migrator::migrations().len());
    }
}
