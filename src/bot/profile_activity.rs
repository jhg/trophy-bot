//! Quiet `Watching` activity on the bot profile (ADR 0011).

use std::time::{Duration, Instant};

use poise::serenity_prelude as serenity;
use sea_orm::DatabaseConnection;
use tokio::sync::{mpsc, watch};

use crate::bot::commands::stats;

const START_DELAY: Duration = Duration::from_secs(10);
const ROTATION_INTERVAL: Duration = Duration::from_secs(60);
pub(super) const STARTUP_ACTIVITY: &str = "Starting up!";

struct ActivityData {
    awards: u64,
    trophies: u64,
    command_runs: i64,
    servers: u64,
    users: u64,
    uptime: Duration,
}

// Text and order live together. Add a closure here to add another theme.
const THEMES: &[fn(&ActivityData) -> String] = &[
    |data| format!("{} awarded trophies!", data.awards),
    |data| format!("{} trophies created!", data.trophies),
    |data| format!("{} commands ran!", data.command_runs),
    |data| format!("Serving {} servers!", data.servers),
    |data| format!("Helping {} users!", data.users),
    |data| {
        let (days, hours, minutes, seconds) = stats::uptime_parts(data.uptime);
        format!("Running seamlessly {days}d {hours}h {minutes}m {seconds}s")
    },
    |_| "Invite me with '/invite'".to_owned(),
    |_| "We are the champion".to_owned(),
    |_| "free trophies, thanks to lenorix.com".to_owned(),
];

/// Runs once for the process. Each shard's Ready context is retained so the
/// same activity can be sent to every shard, including one that reconnects.
pub async fn run(
    db: DatabaseConnection,
    mut ready: mpsc::UnboundedReceiver<serenity::Context>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut contexts: Vec<serenity::Context> = Vec::new();
    let mut current = STARTUP_ACTIVITY.to_owned();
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
                        current = render(next_theme, &ActivityData {
                            awards: snapshot.awards,
                            trophies: snapshot.trophies,
                            command_runs: snapshot.command_runs,
                            servers: ctx.cache.guild_count() as u64,
                            users: ctx.cache.user_count() as u64,
                            uptime: started_at.expect("first Ready starts the timer").elapsed(),
                        });
                        for ctx in &contexts {
                            ctx.set_activity(Some(serenity::ActivityData::watching(current.clone())));
                        }
                        next_theme = (next_theme + 1) % THEMES.len();
                    }
                    Err(error) => log::error!("Profile activity stats read failed: {error:#}"),
                }
            }
        }
    }
    log::info!("Profile activity stopped");
}

fn render(theme: usize, data: &ActivityData) -> String {
    THEMES[theme % THEMES.len()](data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::test_support::fresh_db;

    #[test]
    fn rotation_uses_live_counts_and_reaches_invite() {
        let data = ActivityData {
            trophies: 12,
            awards: 34,
            command_runs: 56,
            servers: 7,
            users: 8,
            uptime: Duration::from_secs(65),
        };
        let texts: Vec<_> = (0..THEMES.len()).map(|theme| render(theme, &data)).collect();
        assert!(texts[0].contains("34"));
        assert!(texts[1].contains("12"));
        assert!(texts[2].contains("56"));
        assert!(texts[3].contains("7"));
        assert!(texts[4].contains("8"));
        assert!(texts[5].contains('1') && texts[5].contains('m'));
        assert!(texts.iter().any(|text| text.contains("/invite")));
        assert_eq!(render(THEMES.len(), &data), texts[0]);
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
