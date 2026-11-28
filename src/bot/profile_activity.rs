//! Quiet `Watching` activity on the bot profile (ADR 0011).

use std::time::{Duration, Instant};

use poise::serenity_prelude as serenity;
use sea_orm::DatabaseConnection;
use tokio::sync::{mpsc, watch};

use crate::bot::commands::stats;
use crate::i18n;

const START_DELAY: Duration = Duration::from_secs(10);
const ROTATION_INTERVAL: Duration = Duration::from_secs(60);
const THEME_COUNT: usize = 8;

/// Runs once for the process. Each shard's Ready context is retained so the
/// same activity can be sent to every shard, including one that reconnects.
pub async fn run(
    db: DatabaseConnection,
    mut ready: mpsc::UnboundedReceiver<serenity::Context>,
    mut shutdown: watch::Receiver<bool>,
) {
    let locale = i18n::resolve(None);
    let startup = i18n::t(&locale, "activity-startup");
    let mut contexts: Vec<serenity::Context> = Vec::new();
    let mut current = startup.clone();
    let mut next_theme = 0;
    let mut started_at = None;
    let mut next_tick = None;

    loop {
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() { break; }
            }
            received = ready.recv() => {
                let Some(ctx) = received else { break; };
                ctx.set_activity(Some(serenity::ActivityData::watching(current.clone())));
                if let Some(existing) = contexts.iter_mut().find(|old| old.shard_id == ctx.shard_id) {
                    *existing = ctx;
                } else {
                    contexts.push(ctx);
                }
                if started_at.is_none() {
                    let now = Instant::now();
                    started_at = Some(now);
                    next_tick = Some(tokio::time::Instant::now() + START_DELAY);
                    log::info!("Profile activity started for {} shard(s)", contexts.len());
                }
            }
            _ = async {
                if let Some(deadline) = next_tick {
                    tokio::time::sleep_until(deadline).await;
                }
            }, if next_tick.is_some() => {
                next_tick = Some(tokio::time::Instant::now() + ROTATION_INTERVAL);
                let Some(ctx) = contexts.first() else { continue; };
                match stats::load_snapshot(&db).await {
                    Ok(snapshot) => {
                        current = render(
                            next_theme,
                            &snapshot,
                            ctx.cache.guild_count() as u64,
                            ctx.cache.user_count() as u64,
                            started_at.expect("first Ready starts the timer").elapsed(),
                        );
                        for ctx in &contexts {
                            ctx.set_activity(Some(serenity::ActivityData::watching(current.clone())));
                        }
                        next_theme = (next_theme + 1) % THEME_COUNT;
                    }
                    Err(error) => log::error!("Profile activity stats read failed: {error:#}"),
                }
            }
        }
    }
    log::info!("Profile activity stopped");
}

fn render(
    theme: usize,
    stats: &stats::StatsSnapshot,
    cached_servers: u64,
    cached_users: u64,
    uptime: Duration,
) -> String {
    let locale = i18n::resolve(None);
    match theme % THEME_COUNT {
        0 => i18n::t_args(
            &locale,
            "activity-awards",
            &[("count", stats.awards.into())],
        ),
        1 => i18n::t_args(
            &locale,
            "activity-trophies",
            &[("count", stats.trophies.into())],
        ),
        2 => i18n::t_args(
            &locale,
            "activity-commands",
            &[("count", stats.command_runs.into())],
        ),
        3 => i18n::t_args(
            &locale,
            "activity-servers",
            &[("count", cached_servers.into())],
        ),
        4 => i18n::t_args(&locale, "activity-users", &[("count", cached_users.into())]),
        5 => i18n::t_args(
            &locale,
            "activity-uptime",
            &[("uptime", stats::format_uptime(&locale, uptime).into())],
        ),
        6 => i18n::t(&locale, "activity-invite"),
        _ => i18n::t(&locale, "activity-champion"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::test_support::fresh_db;

    #[test]
    fn rotation_uses_live_counts_and_reaches_invite() {
        let stats = stats::StatsSnapshot {
            guilds: 3,
            trophies: 12,
            awards: 34,
            command_runs: 56,
        };
        let texts: Vec<_> = (0..THEME_COUNT)
            .map(|theme| render(theme, &stats, 7, 8, Duration::from_secs(65)))
            .collect();
        assert!(texts[0].contains("34"));
        assert!(texts[1].contains("12"));
        assert!(texts[2].contains("56"));
        assert!(texts[3].contains("7"));
        assert!(texts[4].contains("8"));
        assert!(texts[5].contains('1') && texts[5].contains('m'));
        assert!(texts[6].contains("/invite"));
        assert!(texts[7].contains("champion"));
        assert_eq!(render(THEME_COUNT, &stats, 7, 8, Duration::ZERO), texts[0]);
    }

    #[tokio::test]
    async fn shutdown_before_ready_ends_the_worker() {
        let db = fresh_db().await;
        let (ready_tx, ready_rx) = mpsc::unbounded_channel();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let worker = tokio::spawn(run(db, ready_rx, shutdown_rx));
        shutdown_tx
            .send(true)
            .expect("worker still holds the receiver");
        tokio::time::timeout(Duration::from_secs(1), worker)
            .await
            .expect("worker exits promptly")
            .expect("worker did not panic");
        drop(ready_tx);
    }
}
