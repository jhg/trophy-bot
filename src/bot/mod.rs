pub mod buttons;
pub mod commands;
pub mod images;
pub mod panel_updater;
pub mod profile_activity;
pub mod render;
pub mod resolver;
pub mod reward_apply;
pub mod role_trophies;
pub mod util;

use anyhow::{Context as _, Result, ensure};
use sea_orm::DatabaseConnection;
use sea_orm_migration::{MigratorTrait, SchemaManager};
use serenity::all::{Command, GuildId};
use serenity::framework::Framework;
use serenity::prelude::*;

use crate::cli::Cli;
use crate::i18n;
use crate::migrations::Migrator;

async fn prepare_schema(db: &DatabaseConnection) -> Result<()> {
    Migrator::up(db, None)
        .await
        .context("applying pending database migrations")?;
    let schema = SchemaManager::new(db);
    for table in ["role_trophy_rules", "role_trophy_observations"] {
        ensure!(
            schema.has_table(table).await?,
            "database schema is missing {table} after migrations; check the configured DATABASE_URL and migration history"
        );
    }
    ensure!(
        schema.has_column("user_trophies", "awarded_at_known").await?,
        "database schema is missing user_trophies.awarded_at_known after migrations; check the configured DATABASE_URL and migration history"
    );
    Ok(())
}

/// Shared state available to every command invocation (`ctx.data()`).
pub struct Data {
    /// Connection pool to the normalized database (SQLite locally,
    /// PostgreSQL in production), opened from the CLI's `database_url`.
    pub db: DatabaseConnection,
    /// F29: handle used by score-changing commands (award/revoke/clear) to
    /// request a debounced refresh of the guild's leaderboard panel.
    pub panel_signal: panel_updater::PanelSignal,
    pub members_intent: bool,
    activity_ready: tokio::sync::mpsc::UnboundedSender<serenity::all::Context>,
}

/// Unified command error type. Commands bubble errors up with `?`; the
/// framework `on_error` handler logs them and answers the user.
pub type Error = anyhow::Error;
pub type Context<'a> = poise::Context<'a, Data, Error>;

pub struct Bot {
    client: Client,
    shard_start: u32,
    shard_end: u32,
    shard_total: u32,
    test_guild_id: Option<GuildId>,
    /// Background leaderboard-panel updater (F29-F32), joined on shutdown
    /// per ADR 0009.
    panel_task: tokio::task::JoinHandle<()>,
    activity_task: tokio::task::JoinHandle<()>,
    /// Flipped to `true` by `run` to stop the panel updater gracefully.
    panel_shutdown: tokio::sync::watch::Sender<bool>,
}

fn member_events_available(flags: Option<serenity::all::ApplicationFlags>) -> bool {
    flags.is_some_and(|flags| {
        flags.intersects(
            serenity::all::ApplicationFlags::GATEWAY_GUILD_MEMBERS
                | serenity::all::ApplicationFlags::GATEWAY_GUILD_MEMBERS_LIMITED,
        )
    })
}

impl Bot {
    #[inline]
    pub async fn new(args: &Cli) -> Result<Self> {
        let http = serenity::http::Http::new(&args.token);
        let members = match http.get_current_application_info().await {
            Ok(app) => member_events_available(app.flags),
            Err(err) => {
                log::warn!(
                    "Could not check member intent access; role trophy rules are inactive: {err}"
                );
                false
            }
        };
        Self::new_with_members(args, members).await
    }

    pub async fn new_with_members(args: &Cli, members: bool) -> Result<Self> {
        let id = args.bot_id.parse()?;
        let test_guild_id = args.test_guild_id.map(GuildId::from);

        let db = sea_orm::Database::connect(&args.database_url).await?;
        prepare_schema(&db).await?;
        log::info!("Database schema ready");

        let (panel_signal, panel_signals) = panel_updater::signal_channel();
        let (panel_shutdown, panel_shutdown_rx) = tokio::sync::watch::channel(false);
        let (activity_ready, activity_events) = tokio::sync::mpsc::unbounded_channel();

        let intents = serenity::all::GatewayIntents::GUILDS
            | if members {
                serenity::all::GatewayIntents::GUILD_MEMBERS
            } else {
                serenity::all::GatewayIntents::empty()
            };
        if !members {
            log::warn!("Member intent unavailable; role trophy rules are inactive");
        }
        let client = serenity::Client::builder(&args.token, intents)
            .activity(serenity::all::ActivityData::watching(
                profile_activity::STARTUP_ACTIVITY,
            ))
            .application_id(id)
            .framework(Self::framework(
                test_guild_id,
                db.clone(),
                panel_signal,
                activity_ready,
                members,
            ))
            .await?;

        let activity_task = tokio::task::spawn(profile_activity::run(
            db.clone(),
            activity_events,
            panel_shutdown_rx.clone(),
        ));

        // Background panel updater (ADR 0009: stopped + joined by `run`).
        let panel_task = tokio::task::spawn(panel_updater::run(
            db,
            panel_updater::CacheAndHttp {
                cache: client.cache.clone(),
                http: client.http.clone(),
            },
            panel_signals,
            panel_shutdown_rx,
        ));

        log::debug!("Bot {} initialized", id);
        Ok(Self {
            client,
            shard_start: args.shard_start,
            shard_end: args.shard_end,
            shard_total: args.shard_total,
            test_guild_id,
            panel_task,
            activity_task,
            panel_shutdown,
        })
    }

    #[inline]
    fn framework(
        test_guild_id: Option<GuildId>,
        db: DatabaseConnection,
        panel_signal: panel_updater::PanelSignal,
        activity_ready: tokio::sync::mpsc::UnboundedSender<serenity::all::Context>,
        members_intent: bool,
    ) -> impl Framework {
        poise::Framework::builder()
            .options(poise::FrameworkOptions {
                commands: commands::all(),
                on_error: |error| Box::pin(handle_framework_error(error)),
                // rust-parity-plan §2: count SUCCESSFUL executions only.
                // Poise invokes `post_command` only after the command action
                // returned `Ok`, so failed runs never bump the counters
                // (they are logged by `handle_framework_error` instead).
                post_command: |ctx| Box::pin(record_command_run(ctx)),
                event_handler: |ctx, event, framework, data| {
                    Box::pin(async move {
                        if matches!(event, serenity::all::FullEvent::Ready { .. }) {
                            let _ = data.activity_ready.send(ctx.clone());
                        }
                        if data.members_intent
                            && let Err(err) = role_trophies::handle_event(ctx, event, data).await
                        {
                            log::error!("Role trophy event failed: {err:#}");
                        }
                        buttons::handle_event(ctx, event, framework, data).await
                    })
                },
                ..Default::default()
            })
            .setup(move |ctx, _ready, framework| {
                Box::pin(async move {
                    let builders =
                        poise::builtins::create_application_commands(&framework.options().commands);

                    if let Some(guild_id) = test_guild_id {
                        guild_id.set_commands(&ctx.http, builders).await?;
                        log::warn!(
                            "TEST_GUILD_ID is set: slash commands are registered only in guild {}",
                            guild_id
                        );
                    } else {
                        Command::set_global_commands(&ctx.http, builders).await?;
                        log::info!("Sync commands globally");
                    }
                    Ok(Data {
                        db,
                        panel_signal,
                        activity_ready,
                        members_intent,
                    })
                })
            })
            .build()
    }

    #[inline]
    pub async fn run(self) -> Result<()> {
        let Self {
            mut client,
            shard_start,
            shard_end,
            shard_total,
            test_guild_id,
            panel_task,
            activity_task,
            panel_shutdown,
        } = self;

        // One-shot diagnostic: list what Discord actually registered. The
        // JoinHandle is deliberately detached (harmless if dropped during
        // shutdown), so every outcome — success AND failure — must be logged
        // right here; a `?` would vanish with the discarded handle.
        let http = client.http.clone();
        tokio::task::spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_secs(3)).await;

            let listing = if let Some(guild_id) = test_guild_id {
                http.get_guild_commands(guild_id).await
            } else {
                http.get_global_commands().await
            };
            match listing {
                Ok(registered) => {
                    let names: Vec<String> =
                        registered.into_iter().map(|command| command.name).collect();
                    log::info!(
                        "Commands registered on Discord: {}",
                        format_command_listing(&names)
                    );
                }
                Err(error) => {
                    log::error!("Failed to list registered commands after startup: {error:?}");
                }
            }
        });

        log::info!("Starting bot");
        let shard_manager = client.shard_manager.clone();
        let mut runner = tokio::task::spawn(async move {
            client
                .start_shard_range(shard_start..shard_end, shard_total)
                .await
        });

        let early_exit = until_shutdown_or_runner_exit(shutdown_signal(), &mut runner).await;
        match &early_exit {
            None => log::info!("Shutdown signal received, stopping shards"),
            Some(_) => {
                log::error!("Shard runner exited before any shutdown signal; shutting down")
            }
        }
        // ADR 0009: background workers stop on the same signal (or on the
        // runner dying early — otherwise the panel updater would keep
        // sweeping a dead bot forever).
        let _ = panel_shutdown.send(true);
        shard_manager.shutdown_all().await;
        if let Err(join_error) = panel_task.await {
            log::error!("Panel updater task failed to join: {join_error}");
        }
        if let Err(join_error) = activity_task.await {
            log::error!("Profile activity task failed to join: {join_error}");
        }
        let runner_result = match early_exit {
            Some(result) => result,
            None => runner.await,
        };
        runner_result?.map_err(|e| e.into())
    }
}

/// Waits for a shutdown signal, but also notices the shard runner finishing
/// on its own (invalid token, gateway boot failure) so the process exits and
/// a supervisor can restart it instead of hanging in signal-wait forever with
/// the panel updater still sweeping. Returns `Some(join_result)` when the
/// runner exited first, `None` on a shutdown request. A failed signal
/// listener is treated as a shutdown request (logged) so cleanup still runs.
async fn until_shutdown_or_runner_exit<T>(
    shutdown: impl std::future::Future<Output = Result<()>>,
    runner: &mut tokio::task::JoinHandle<T>,
) -> Option<std::result::Result<T, tokio::task::JoinError>> {
    tokio::select! {
        signal = shutdown => {
            if let Err(error) = signal {
                log::error!("Shutdown signal listener failed, stopping anyway: {error:?}");
            }
            None
        }
        result = runner => Some(result),
    }
}

/// Renders the startup command-listing diagnostic: `N (a, b, c)` or `none`.
fn format_command_listing(names: &[String]) -> String {
    if names.is_empty() {
        "none".to_owned()
    } else {
        format!("{} ({})", names.len(), names.join(", "))
    }
}

/// `post_command` hook (rust-parity-plan §2): bump the success-only run
/// counters for every command, keyed like the legacy dispatcher.
async fn record_command_run(ctx: Context<'_>) {
    let command = root_command_name(ctx.parent_commands(), ctx.command());
    record_run_counters(&ctx.data().db, command).await;
}

/// Legacy parity: run counters are keyed by the TOP-LEVEL command name
/// (`data.commands.${interaction.commandName}`, events/command.js), so
/// subcommand invocations like `/rewards add` count under `rewards`.
fn root_command_name<'a>(
    parents: &'a [&'a poise::Command<Data, Error>],
    invoked: &'a poise::Command<Data, Error>,
) -> &'a str {
    parents
        .first()
        .map_or(invoked.name.as_str(), |root| root.name.as_str())
}

/// Bumps the `total` + per-command counters in `bot_stats`. Failures are
/// logged and swallowed: a counter error must never surface to a user whose
/// command already succeeded.
async fn record_run_counters(db: &DatabaseConnection, command: &str) {
    if let Err(error) = commands::stats::record_successful_run(db, command).await {
        log::error!("Failed to record /{command} run in bot_stats: {error:?}");
    }
}

/// Central error handler (rust-parity-plan §2): EVERY error path logs with
/// guild/user/command context and answers the user with a friendly localized
/// error embed. No path panics the process or leaves the interaction hanging.
async fn handle_framework_error(error: poise::FrameworkError<'_, Data, Error>) {
    if let poise::FrameworkError::Setup { error, .. } = &error {
        log::error!("Framework setup failed: {error:?}");
        return;
    }

    let Some(ctx) = error.ctx() else {
        log::error!("Framework error without interaction context: {error}");
        return;
    };

    let command = ctx.command().qualified_name.clone();
    let guild = ctx.guild_id().map(|g| g.get());
    let user = ctx.author().id.get();
    let locale = util::locale(&ctx);

    let description = match &error {
        poise::FrameworkError::Command { error, .. } => {
            log::error!("Command /{command} failed (guild={guild:?}, user={user}): {error:?}");
            i18n::t(&locale, "common-error-generic")
        }
        poise::FrameworkError::CommandPanic { payload, .. } => {
            log::error!("Command /{command} panicked (guild={guild:?}, user={user}): {payload:?}");
            i18n::t(&locale, "common-error-generic")
        }
        poise::FrameworkError::CooldownHit {
            remaining_cooldown, ..
        } => {
            let seconds = remaining_cooldown.as_secs().max(1);
            log::debug!(
                "Cooldown hit on /{command} (guild={guild:?}, user={user}): {seconds}s left"
            );
            i18n::t_args(
                &locale,
                "common-error-cooldown",
                &[("seconds", seconds.into())],
            )
        }
        poise::FrameworkError::MissingUserPermissions {
            missing_permissions,
            ..
        } => {
            log::warn!(
                "User {user} lacks permissions {missing_permissions:?} for /{command} (guild={guild:?})"
            );
            i18n::t(&locale, "common-error-missing-user-permissions")
        }
        poise::FrameworkError::MissingBotPermissions {
            missing_permissions,
            ..
        } => {
            log::warn!(
                "Bot lacks permissions {missing_permissions} for /{command} (guild={guild:?}, user={user})"
            );
            i18n::t_args(
                &locale,
                "common-error-missing-bot-permissions",
                &[("permissions", missing_permissions.to_string().into())],
            )
        }
        poise::FrameworkError::GuildOnly { .. } => {
            log::debug!("/{command} used outside a guild by user {user}");
            i18n::t(&locale, "common-error-guild-only")
        }
        poise::FrameworkError::NotAnOwner { .. } => {
            log::warn!("Non-owner {user} tried owner-only /{command} (guild={guild:?})");
            i18n::t(&locale, "common-error-not-owner")
        }
        poise::FrameworkError::ArgumentParse { error, input, .. } => {
            log::warn!(
                "Argument parse error on /{command} (guild={guild:?}, user={user}, input={input:?}): {error}"
            );
            i18n::t(&locale, "common-error-invalid-input")
        }
        other => {
            log::error!("Framework error on /{command} (guild={guild:?}, user={user}): {other}");
            i18n::t(&locale, "common-error-generic")
        }
    };

    // `reply_error_ephemeral`, not the plain `reply_error`: commands that
    // deferred PUBLICLY before failing (/leaderboard, /show, the /create and
    // /edit image paths) would otherwise surface the error publicly —
    // Discord locks a deferred response's visibility at defer time (§2: all
    // error replies are ephemeral).
    if let Err(reply_error) = util::reply_error_ephemeral(ctx, description).await {
        log::error!(
            "Failed to deliver error reply for /{command} (guild={guild:?}, user={user}): {reply_error:?}"
        );
    }
}

/// Waits for Ctrl+C (SIGINT) or, on Unix, SIGTERM (sent by `docker stop`).
async fn shutdown_signal() -> Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result?,
            _ = sigterm.recv() => {},
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{
        ActiveModelTrait, ColumnTrait, ConnectOptions, Database, EntityTrait, QueryFilter, Set,
    };

    #[tokio::test]
    async fn startup_upgrades_existing_database_without_losing_guilds() {
        let mut options = ConnectOptions::new("sqlite::memory:");
        options.max_connections(1).sqlx_logging(false);
        let db = Database::connect(options).await.unwrap();
        Migrator::up(&db, Some(1)).await.unwrap();
        crate::entities::guilds::ActiveModel {
            id: Set(42),
            is_safe: Set(false),
            created_at: Set(chrono::Utc::now().naive_utc()),
            updated_at: Set(chrono::Utc::now().naive_utc()),
        }
        .insert(&db)
        .await
        .unwrap();

        prepare_schema(&db).await.unwrap();
        prepare_schema(&db).await.unwrap();
        assert!(
            crate::entities::guilds::Entity::find_by_id(42)
                .one(&db)
                .await
                .unwrap()
                .is_some()
        );
        assert!(Migrator::get_pending_migrations(&db).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn startup_rejects_schema_drift_even_if_migrations_are_recorded() {
        let db = crate::domain::test_support::fresh_db().await;
        SchemaManager::new(&db)
            .drop_table(
                sea_orm::sea_query::Table::drop()
                    .table("role_trophy_observations")
                    .to_owned(),
            )
            .await
            .unwrap();
        let error = prepare_schema(&db).await.unwrap_err().to_string();
        assert!(error.contains("role_trophy_observations"), "{error}");
    }

    #[test]
    fn member_intent_requires_either_application_access_flag() {
        use serenity::all::ApplicationFlags;
        assert!(!member_events_available(None));
        assert!(!member_events_available(Some(ApplicationFlags::empty())));
        assert!(member_events_available(Some(ApplicationFlags::GATEWAY_GUILD_MEMBERS)));
        assert!(member_events_available(Some(ApplicationFlags::GATEWAY_GUILD_MEMBERS_LIMITED)));
    }
    use crate::domain::test_support::fresh_db;
    use crate::entities::bot_stats;

    /// The two parameterized error messages must interpolate their arguments.
    #[test]
    fn framework_error_messages_interpolate_arguments() {
        let locale = i18n::resolve(None);

        for seconds in [1u64, 7] {
            let cooldown = i18n::t_args(
                &locale,
                "common-error-cooldown",
                &[("seconds", seconds.into())],
            );
            assert_ne!(cooldown, "common-error-cooldown");
            assert!(
                cooldown.contains(&seconds.to_string()),
                "cooldown message missing {seconds}: {cooldown}"
            );
        }

        let bot_permissions = i18n::t_args(
            &locale,
            "common-error-missing-bot-permissions",
            &[("permissions", "Manage Roles".into())],
        );
        assert_ne!(bot_permissions, "common-error-missing-bot-permissions");
        assert!(
            bot_permissions.contains("Manage Roles"),
            "got: {bot_permissions}"
        );
    }

    // -- success-only run counters (post_command hook) -----------------------

    async fn counter(db: &DatabaseConnection, name: &str) -> Option<i64> {
        bot_stats::Entity::find()
            .filter(bot_stats::Column::Name.eq(name))
            .one(db)
            .await
            .expect("read counter")
            .map(|row| row.total)
    }

    #[tokio::test]
    async fn record_run_counters_bumps_total_and_per_command() {
        let db = fresh_db().await;

        record_run_counters(&db, "award").await;
        record_run_counters(&db, "award").await;
        record_run_counters(&db, "stats").await;

        assert_eq!(counter(&db, "total").await, Some(3));
        assert_eq!(counter(&db, "award").await, Some(2));
        assert_eq!(counter(&db, "stats").await, Some(1));
    }

    /// The hook swallows database errors (here: no `bot_stats` table at all)
    /// — a counter failure must never take down an already-answered command.
    #[tokio::test]
    async fn record_run_counters_swallows_database_errors() {
        let mut options = ConnectOptions::new("sqlite::memory:");
        options.max_connections(1).sqlx_logging(false);
        let db = Database::connect(options)
            .await
            .expect("connect to in-memory sqlite");

        record_run_counters(&db, "award").await; // must not panic or error
    }

    /// Legacy parity: `/rewards add` counts under `rewards`, exactly like the
    /// old dispatcher's `data.commands.${interaction.commandName}`.
    #[test]
    fn run_counters_are_keyed_by_top_level_command_name() {
        let all = commands::all();
        let rewards = all
            .iter()
            .find(|c| c.name == "rewards")
            .expect("rewards registered");
        let add = rewards
            .subcommands
            .iter()
            .find(|c| c.name == "add")
            .expect("rewards add registered");
        assert_eq!(root_command_name(&[rewards], add), "rewards");

        let ping = all
            .iter()
            .find(|c| c.name == "ping")
            .expect("ping registered");
        assert_eq!(root_command_name(&[], ping), "ping");
    }

    // -- startup command-listing diagnostic ----------------------------------

    #[test]
    fn command_listing_formats_names_and_empty_case() {
        assert_eq!(format_command_listing(&[]), "none");
        let names = ["ping".to_owned(), "award".to_owned(), "stats".to_owned()];
        assert_eq!(format_command_listing(&names), "3 (ping, award, stats)");
    }

    // -- shutdown vs. early shard-runner exit ---------------------------------

    #[tokio::test]
    async fn shutdown_signal_wins_while_runner_is_alive() {
        let mut runner = tokio::task::spawn(async {
            tokio::time::sleep(tokio::time::Duration::from_secs(3600)).await;
            7u8
        });
        let exit = until_shutdown_or_runner_exit(async { Ok(()) }, &mut runner).await;
        assert!(
            exit.is_none(),
            "a shutdown signal must not report an early exit"
        );
        runner.abort();
    }

    #[tokio::test]
    async fn early_runner_exit_is_detected_without_a_signal() {
        let mut runner = tokio::task::spawn(async { 7u8 });
        let exit =
            until_shutdown_or_runner_exit(std::future::pending::<Result<()>>(), &mut runner).await;
        let join_result = exit.expect("runner death must end the wait");
        assert_eq!(join_result.expect("runner task joined"), 7);
    }

    /// A broken signal listener degrades to an immediate shutdown request so
    /// the cleanup path (panel updater, shards) still runs.
    #[tokio::test]
    async fn failed_signal_listener_is_treated_as_shutdown() {
        let mut runner = tokio::task::spawn(async {
            tokio::time::sleep(tokio::time::Duration::from_secs(3600)).await;
            7u8
        });
        let exit = until_shutdown_or_runner_exit(
            async { Err(anyhow::anyhow!("no signal handler")) },
            &mut runner,
        )
        .await;
        assert!(exit.is_none());
        runner.abort();
    }
}
