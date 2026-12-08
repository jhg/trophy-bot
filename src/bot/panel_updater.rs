//! Background leaderboard-panel updater and the panel persistence layer.
//!
//! Spec: docs/specs/commands-admin.md §/panel "Rust target". Fixes owned
//! here (rust-parity-plan §3):
//! - F29: panels refresh **event-driven** — `/award`, `/revoke` and `/clear`
//!   notify the matching user or role board, and a per-guild debounce
//!   coalesces bursts (a 50-copy bulk award triggers ONE re-render). A low-frequency
//!   reconciliation sweep (~15 min) still walks every panel so drift from
//!   missed signals or restarts heals itself — unlike the legacy loop
//!   (60 s + 1 s/guild ≈ 42 min full cycle at production scale) it is a
//!   safety net, not the primary mechanism. The sweep runs on its OWN task
//!   ([`SweepSlot`]) so debounced signals keep being serviced while it
//!   paces through hundreds of panels.
//! - F31: [`save_panel`] is only called by `/panel create` AFTER the panel
//!   message was successfully sent — no record ever points at a stub.
//! - F32: a refresh deletes a record only after Discord confirms the channel
//!   is accessible and its message is gone. Ambiguous 404s are kept for retry.
//!   The delete is keyed on the exact message
//!   that 404'd, so a record concurrently replaced by `/panel create`
//!   survives instead of being destroyed by a stale sweep snapshot.
//!
//! Rendering goes through the shared `crate::bot::render` path (same code
//! as `/leaderboard`, F13-F16): page 1, no footer, default locale — panels
//! are guild-public content with no interaction locale to inherit.
//!
//! Lifecycle (ADR 0009): the task is spawned by `Bot::new`, stops when the
//! shutdown `watch` channel flips (or every sender is dropped), and
//! `Bot::run` joins it after the shards are shut down.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use poise::serenity_prelude as serenity;
use sea_orm::sea_query::OnConflict;
use sea_orm::{
    ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, Set, TransactionTrait,
};
use tokio::sync::{mpsc, watch};

use crate::bot::render;
use crate::entities::{guilds, leaderboard_panels};
use crate::i18n::{self, LanguageIdentifier};

/// Debounce window per guild: a burst of awards inside this window causes a
/// single refresh, and a steady stream still refreshes once per window
/// (the first signal fixes the deadline; later ones coalesce into it).
pub(crate) const DEBOUNCE: Duration = Duration::from_secs(5);

/// Low-frequency reconciliation sweep interval (F29/F32).
pub(crate) const SWEEP_INTERVAL: Duration = Duration::from_secs(15 * 60);

/// Delay before the FIRST sweep after startup — soon enough to clean the
/// imported stale rows on day one, late enough to let the gateway settle.
const INITIAL_SWEEP_DELAY: Duration = Duration::from_secs(60);

/// Pause between guilds inside a sweep (rate-limit friendliness; the legacy
/// loop used the same 1 s spacing).
const SWEEP_PACING: Duration = Duration::from_secs(1);

// ---------------------------------------------------------------------------
// Signal handle (lives on `Data`)
// ---------------------------------------------------------------------------

/// Cheap cloneable handle used by score-changing commands to request a
/// debounced panel refresh for a guild (F29).
#[derive(Clone)]
pub struct PanelSignal(mpsc::UnboundedSender<RefreshRequest>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoardTarget {
    Users,
    Roles,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RefreshRequest {
    guild_id: i64,
    target: BoardTarget,
}

impl PanelSignal {
    /// Fire-and-forget: never blocks a command handler. A send failure only
    /// happens when the updater task is gone (shutdown), so it is logged
    /// and swallowed.
    pub fn notify(&self, guild_id: i64) {
        if self
            .0
            .send(RefreshRequest {
                guild_id,
                target: BoardTarget::Users,
            })
            .is_err()
        {
            log::warn!("Panel updater not running; dropped a user-board refresh signal");
        }
    }

    /// Request a role board refresh without rerendering user boards.
    pub fn notify_roles(&self, guild_id: i64) {
        if self
            .0
            .send(RefreshRequest {
                guild_id,
                target: BoardTarget::Roles,
            })
            .is_err()
        {
            log::warn!("Panel updater not running; dropped a role-board refresh signal");
        }
    }
}

/// Creates the signal channel pair: the sender goes into `Data`, the
/// receiver into [`run`].
pub(crate) fn signal_channel() -> (PanelSignal, mpsc::UnboundedReceiver<RefreshRequest>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (PanelSignal(tx), rx)
}

/// Cache + HTTP pair for Discord calls outside an interaction context.
/// `Bot::new` builds it from the serenity client's shared handles.
#[derive(Clone)]
pub struct CacheAndHttp {
    pub cache: Arc<serenity::Cache>,
    pub http: Arc<serenity::Http>,
}

impl serenity::CacheHttp for CacheAndHttp {
    fn http(&self) -> &serenity::Http {
        &self.http
    }

    fn cache(&self) -> Option<&Arc<serenity::Cache>> {
        Some(&self.cache)
    }
}

// ---------------------------------------------------------------------------
// Debounce queue (pure, testable)
// ---------------------------------------------------------------------------

/// Per-guild debounce bookkeeping. A guild's FIRST signal fixes its
/// deadline at `now + delay`; further signals before the deadline coalesce
/// (they do NOT push the deadline out, so a constant stream of awards still
/// refreshes the panel once per window instead of starving it).
pub(crate) struct DebounceQueue {
    delay: Duration,
    pending: HashMap<i64, (Instant, BoardTarget)>,
}

impl DebounceQueue {
    pub(crate) fn new(delay: Duration) -> Self {
        Self {
            delay,
            pending: HashMap::new(),
        }
    }

    /// Records a refresh request for `guild_id` observed at `now`.
    #[cfg(test)]
    pub(crate) fn signal(&mut self, guild_id: i64, now: Instant) {
        self.signal_target(guild_id, BoardTarget::Users, now);
    }

    fn signal_target(&mut self, guild_id: i64, target: BoardTarget, now: Instant) {
        self.pending
            .entry(guild_id)
            .and_modify(|(_, pending)| {
                *pending = if *pending == target {
                    target
                } else {
                    BoardTarget::All
                };
            })
            .or_insert((now + self.delay, target));
    }

    /// The earliest pending deadline, if any — what the run loop sleeps on.
    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.pending.values().map(|(deadline, _)| *deadline).min()
    }

    /// Removes and returns the single earliest-due guild, if any. The run
    /// loop drains due guilds one per select-iteration (F1) so it stays
    /// responsive to shutdown and incoming signals instead of blocking on the
    /// whole batch; Serenity's HTTP layer paces the actual API calls.
    #[cfg(test)]
    pub(crate) fn take_one_due(&mut self, now: Instant) -> Option<i64> {
        self.take_one_due_refresh(now).map(|(guild_id, _)| guild_id)
    }

    fn take_one_due_refresh(&mut self, now: Instant) -> Option<(i64, BoardTarget)> {
        let guild_id = self
            .pending
            .iter()
            .filter(|(_, (deadline, _))| *deadline <= now)
            .min_by_key(|(_, (deadline, _))| *deadline)
            .map(|(guild_id, _)| *guild_id)?;
        self.pending
            .remove(&guild_id)
            .map(|(_, target)| (guild_id, target))
    }
}

// ---------------------------------------------------------------------------
// Persistence helpers (leaderboard_panels table)
// ---------------------------------------------------------------------------

/// The guild's panel record, if one exists (one per guild — PK).
pub(crate) async fn get_panel(
    db: &DatabaseConnection,
    guild_id: i64,
) -> anyhow::Result<Option<leaderboard_panels::Model>> {
    Ok(leaderboard_panels::Entity::find_by_id(guild_id)
        .one(db)
        .await?)
}

/// Every panel record, in stable guild order (sweep input).
pub(crate) async fn all_panels(
    db: &DatabaseConnection,
) -> anyhow::Result<Vec<leaderboard_panels::Model>> {
    Ok(leaderboard_panels::Entity::find()
        .order_by_asc(leaderboard_panels::Column::GuildId)
        .all(db)
        .await?)
}

/// Records the panel message for a guild, replacing any previous record
/// (one panel per guild — PK upsert). Auto-registers the guild row so the
/// foreign key holds without clobbering an existing row.
///
/// F31: callers MUST invoke this only after the Discord message was
/// successfully sent.
pub(crate) async fn save_panel(
    db: &DatabaseConnection,
    guild_id: i64,
    channel_id: i64,
    message_id: i64,
) -> anyhow::Result<()> {
    save_panel_kind(db, guild_id, channel_id, message_id, "users").await
}

pub(crate) async fn save_panel_kind(
    db: &DatabaseConnection,
    guild_id: i64,
    channel_id: i64,
    message_id: i64,
    kind: &str,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        matches!(kind, "users" | "roles"),
        "unsupported leaderboard panel kind"
    );
    let now = chrono::Utc::now().naive_utc();
    let txn = db.begin().await?;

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

    leaderboard_panels::Entity::insert(leaderboard_panels::ActiveModel {
        guild_id: Set(guild_id),
        channel_id: Set(channel_id),
        message_id: Set(message_id),
        kind: Set(kind.to_owned()),
        created_at: Set(now),
        updated_at: Set(now),
    })
    .on_conflict(
        OnConflict::column(leaderboard_panels::Column::GuildId)
            .update_columns([
                leaderboard_panels::Column::ChannelId,
                leaderboard_panels::Column::MessageId,
                leaderboard_panels::Column::Kind,
                leaderboard_panels::Column::UpdatedAt,
            ])
            .to_owned(),
    )
    .exec_without_returning(&txn)
    .await?;

    txn.commit().await?;
    Ok(())
}

/// Deletes the guild's panel record. Returns whether one existed.
pub(crate) async fn remove_panel(db: &DatabaseConnection, guild_id: i64) -> anyhow::Result<bool> {
    let result = leaderboard_panels::Entity::delete_by_id(guild_id)
        .exec(db)
        .await?;
    Ok(result.rows_affected > 0)
}

/// Deletes the guild's panel record ONLY if it still points at
/// `message_id`. Returns whether a row was removed.
///
/// This is the F32 cleanup path: a refresh works on a possibly stale
/// snapshot (the sweep paces ~1 s per panel over hundreds of rows), and
/// `/panel create` may have concurrently replaced the record with a fresh
/// message. An unconditional delete-by-guild would then destroy the fresh
/// record and orphan the new panel — so the delete is keyed on the exact
/// message that 404'd.
pub(crate) async fn remove_panel_if_message(
    db: &DatabaseConnection,
    guild_id: i64,
    message_id: i64,
) -> anyhow::Result<bool> {
    let result = leaderboard_panels::Entity::delete_many()
        .filter(leaderboard_panels::Column::GuildId.eq(guild_id))
        .filter(leaderboard_panels::Column::MessageId.eq(message_id))
        .exec(db)
        .await?;
    Ok(result.rows_affected > 0)
}

/// Marks a successful render (`updated_at` doubles as "last successful
/// render" for the sweep). A vanished row is a no-op, not an error.
pub(crate) async fn touch_panel(db: &DatabaseConnection, guild_id: i64) -> anyhow::Result<()> {
    leaderboard_panels::Entity::update_many()
        .set(leaderboard_panels::ActiveModel {
            updated_at: Set(chrono::Utc::now().naive_utc()),
            ..Default::default()
        })
        .filter(leaderboard_panels::Column::GuildId.eq(guild_id))
        .exec(db)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Refresh outcome handling (F32)
// ---------------------------------------------------------------------------

/// What a refresh attempt did to the panel record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelFate {
    /// The guild has no panel record — nothing to do.
    NoPanel,
    /// Message edited; `updated_at` bumped.
    Updated,
    /// An accessible channel has no such message — record removed (F32).
    RemovedDead,
    /// The target was gone (404) but the record no longer points at it —
    /// `/panel create` replaced the panel while this refresh was in flight.
    /// The fresh record is left untouched.
    Superseded,
    /// Transient failure (network, permissions) — record kept for retry.
    KeptAfterError,
}

/// How an edit attempt failed, already classified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditFailure {
    /// Discord confirmed the message is absent in an accessible channel.
    DeadTarget,
    /// Anything else — uncertain or recoverable, never destroys the record.
    Transient,
}

/// Discord's "Unknown Message" code. HTTP status alone cannot distinguish a
/// deleted message from a channel that the bot cannot currently inspect.
fn unknown_message(error: &serenity::Error) -> bool {
    matches!(error,
        serenity::Error::Http(serenity::HttpError::UnsuccessfulRequest(response))
            if response.status_code == serenity::StatusCode::NOT_FOUND
                && response.error.code == 10008
    )
}

/// Only remove a panel after Discord lets us read its channel and confirms
/// that its message is absent. An inaccessible channel remains ambiguous.
async fn classify_error(
    error: &serenity::Error,
    http: &serenity::Http,
    channel: serenity::ChannelId,
    message: serenity::MessageId,
) -> EditFailure {
    if !unknown_message(error) || http.get_channel(channel).await.is_err() {
        return EditFailure::Transient;
    }
    match http.get_message(channel, message).await {
        Err(ref error) if unknown_message(error) => EditFailure::DeadTarget,
        _ => EditFailure::Transient,
    }
}

/// Applies an edit attempt's outcome to the DB: success bumps
/// `updated_at`, a dead target removes the record (F32), a transient
/// failure keeps it untouched for the next signal/sweep.
///
/// Takes the panel model the refresh worked on so the dead-target delete is
/// keyed on the exact message that 404'd — a record concurrently replaced
/// by `/panel create` survives ([`PanelFate::Superseded`]).
pub(crate) async fn settle_refresh(
    db: &DatabaseConnection,
    panel: &leaderboard_panels::Model,
    outcome: Result<(), EditFailure>,
) -> anyhow::Result<PanelFate> {
    let guild_id = panel.guild_id;
    match outcome {
        Ok(()) => {
            touch_panel(db, guild_id).await?;
            Ok(PanelFate::Updated)
        }
        Err(EditFailure::DeadTarget) => {
            if remove_panel_if_message(db, guild_id, panel.message_id).await? {
                log::info!(
                    "Removed panel record for guild {guild_id}: target channel/message is gone (F32)"
                );
                Ok(PanelFate::RemovedDead)
            } else {
                log::info!(
                    "Panel record for guild {guild_id} was replaced while refreshing message {}: keeping the fresh record",
                    panel.message_id
                );
                Ok(PanelFate::Superseded)
            }
        }
        Err(EditFailure::Transient) => Ok(PanelFate::KeptAfterError),
    }
}

// ---------------------------------------------------------------------------
// Rendering + Discord glue
// ---------------------------------------------------------------------------

/// Guild display name for the panel title: cache first, one HTTP fetch as
/// fallback, localized placeholder if both fail (never aborts a refresh).
async fn guild_display_name(
    cache_http: &impl serenity::CacheHttp,
    guild_id: serenity::GuildId,
    locale: &LanguageIdentifier,
) -> String {
    if let Some(cache) = cache_http.cache()
        && let Some(guild) = cache.guild(guild_id)
    {
        return guild.name.to_string();
    }
    match guild_id.to_partial_guild(cache_http).await {
        Ok(guild) => guild.name.to_string(),
        Err(error) => {
            log::debug!("Could not resolve name of guild {guild_id} for its panel: {error}");
            i18n::t(locale, "leaderboard-guild-fallback")
        }
    }
}

/// Best-effort deletion of a panel's Discord message (F30). Failures are
/// logged, never propagated — the caller proceeds either way.
pub(crate) async fn delete_panel_message(
    http: impl AsRef<serenity::Http>,
    panel: &leaderboard_panels::Model,
) {
    let (Ok(channel_id), Ok(message_id)) = (
        u64::try_from(panel.channel_id),
        u64::try_from(panel.message_id),
    ) else {
        return; // Corrupt ids cannot address a real message.
    };
    if let Err(error) = serenity::ChannelId::new(channel_id)
        .delete_message(http, serenity::MessageId::new(message_id))
        .await
    {
        log::warn!(
            "Could not delete panel message (guild={}, channel={channel_id}, message={message_id}): {error}",
            panel.guild_id
        );
    }
}

/// Re-renders one panel record and edits its message, then settles the
/// record per the outcome. Render errors (DB) propagate; Discord errors are
/// classified and settled (F32).
pub(crate) async fn refresh_panel(
    db: &DatabaseConnection,
    cache_http: &impl serenity::CacheHttp,
    panel: &leaderboard_panels::Model,
) -> anyhow::Result<PanelFate> {
    let (Ok(guild), Ok(channel), Ok(message)) = (
        u64::try_from(panel.guild_id),
        u64::try_from(panel.channel_id),
        u64::try_from(panel.message_id),
    ) else {
        // Ids that cannot be snowflakes can never resolve: dead by definition.
        return settle_refresh(db, panel, Err(EditFailure::DeadTarget)).await;
    };
    let guild_id = serenity::GuildId::new(guild);

    let locale = i18n::resolve(None);
    let guild_name = guild_display_name(cache_http, guild_id, &locale).await;
    let embed = if panel.kind == "roles" {
        let role_names = cache_http
            .cache()
            .and_then(|cache| cache.guild(guild_id))
            .map(|guild| {
                guild
                    .roles
                    .iter()
                    .map(|(id, role)| (id.get() as i64, role.name.clone()))
                    .collect()
            });
        render::render_role_leaderboard(
            db,
            panel.guild_id,
            role_names.as_ref(),
            &guild_name,
            1,
            &locale,
            false,
        )
        .await?
    } else {
        if panel.kind != "users" {
            log::warn!(
                "Unknown leaderboard panel kind for guild {}; rendering user leaderboard",
                panel.guild_id
            );
        }
        render::render_leaderboard(db, cache_http, guild_id, &guild_name, 1, &locale, false).await?
    };

    let edit = serenity::ChannelId::new(channel)
        .edit_message(
            cache_http,
            serenity::MessageId::new(message),
            serenity::EditMessage::new()
                .content("\u{200b}")
                .embed(embed),
        )
        .await;

    let outcome = match edit {
        Ok(_) => Ok(()),
        Err(error) => {
            let failure = classify_error(
                &error,
                cache_http.http(),
                serenity::ChannelId::new(channel),
                serenity::MessageId::new(message),
            )
            .await;
            log::warn!(
                "Panel edit failed (guild={}, channel={channel}, message={message}, {failure:?}): {error}",
                panel.guild_id
            );
            Err(failure)
        }
    };
    settle_refresh(db, panel, outcome).await
}

/// Debounced-path refresh: loads the guild's record (it may have been
/// deleted since the signal) and refreshes it.
async fn refresh_guild(
    db: &DatabaseConnection,
    cache_http: &impl serenity::CacheHttp,
    guild_id: i64,
    target: BoardTarget,
) -> anyhow::Result<PanelFate> {
    match get_panel(db, guild_id).await? {
        None => Ok(PanelFate::NoPanel),
        Some(panel)
            if target == BoardTarget::All
                || (target == BoardTarget::Roles && panel.kind == "roles")
                || (target == BoardTarget::Users && panel.kind != "roles") =>
        {
            refresh_panel(db, cache_http, &panel).await
        }
        Some(_) => Ok(PanelFate::NoPanel),
    }
}

/// Full reconciliation sweep (F29 safety net + F32 cleanup): refreshes every
/// recorded panel with gentle pacing, aborting early on shutdown.
async fn reconcile_all(
    db: &DatabaseConnection,
    cache_http: &impl serenity::CacheHttp,
    shutdown: &watch::Receiver<bool>,
) {
    let panels = match all_panels(db).await {
        Ok(panels) => panels,
        Err(error) => {
            log::error!("Panel sweep could not list panels: {error:#}");
            return;
        }
    };
    log::info!(
        "Panel reconciliation sweep started: {} panels",
        panels.len()
    );

    let (mut updated, mut removed, mut kept) = (0usize, 0usize, 0usize);
    for panel in &panels {
        if *shutdown.borrow() {
            log::info!("Panel sweep aborted by shutdown");
            return;
        }
        match refresh_panel(db, cache_http, panel).await {
            Ok(PanelFate::Updated) => updated += 1,
            Ok(PanelFate::RemovedDead) => removed += 1,
            Ok(_) => kept += 1,
            Err(error) => {
                kept += 1;
                log::error!(
                    "Panel sweep refresh failed (guild={}): {error:#}",
                    panel.guild_id
                );
            }
        }
        tokio::time::sleep(SWEEP_PACING).await;
    }
    log::info!(
        "Panel reconciliation sweep finished: {updated} updated, {removed} removed as dead, {kept} kept after errors"
    );
}

/// Holds at most one in-flight sweep task. Sweeps run on their OWN task so
/// the updater loop keeps servicing debounced signals while a sweep paces
/// through hundreds of panels (F29: the sweep is a safety net and must not
/// starve the primary event-driven path). A sweep tick that lands while the
/// previous sweep is still running is skipped, never queued.
pub(crate) struct SweepSlot(Option<tokio::task::JoinHandle<()>>);

impl SweepSlot {
    pub(crate) fn new() -> Self {
        Self(None)
    }

    /// True while a previously started sweep is still running.
    pub(crate) fn busy(&self) -> bool {
        self.0.as_ref().is_some_and(|task| !task.is_finished())
    }

    /// Spawns `sweep` unless one is still in flight; reports whether it
    /// actually started.
    pub(crate) fn try_start<F>(&mut self, sweep: F) -> bool
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        if self.busy() {
            return false;
        }
        self.0 = Some(tokio::spawn(sweep));
        true
    }

    /// Aborts and drains any in-flight sweep (shutdown path: covers the
    /// channel-closed exit, where the shutdown flag never flips and the
    /// sweep would otherwise keep pacing to the end).
    pub(crate) async fn shutdown(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
            let _ = task.await;
        }
    }
}

/// The background task: reacts to debounced per-guild signals (F29) and
/// runs the periodic reconciliation sweep. Exits when the shutdown watch
/// flips to `true` or either channel closes (ADR 0009).
pub async fn run(
    db: DatabaseConnection,
    cache_http: CacheAndHttp,
    mut signals: mpsc::UnboundedReceiver<RefreshRequest>,
    mut shutdown: watch::Receiver<bool>,
) {
    log::info!("Panel updater started (debounce {DEBOUNCE:?}, sweep every {SWEEP_INTERVAL:?})");
    let mut queue = DebounceQueue::new(DEBOUNCE);
    let mut sweep_slot = SweepSlot::new();
    let mut sweep = tokio::time::interval_at(
        tokio::time::Instant::now() + INITIAL_SWEEP_DELAY,
        SWEEP_INTERVAL,
    );
    sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        let deadline = queue.next_deadline();
        // Placeholder far-future deadline when idle; the branch is disabled
        // via its precondition, so it never actually fires then.
        let wake = deadline
            .map(tokio::time::Instant::from_std)
            .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(3600));

        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            received = signals.recv() => match received {
                Some(request) => queue.signal_target(request.guild_id, request.target, Instant::now()),
                None => break, // every command handle dropped — shutting down
            },
            // The sweep runs on its own task (SweepSlot) so this loop keeps
            // servicing debounced signals while it paces through the panels.
            _ = sweep.tick() => {
                let started = sweep_slot.try_start({
                    let db = db.clone();
                    let cache_http = cache_http.clone();
                    let shutdown = shutdown.clone();
                    async move { reconcile_all(&db, &cache_http, &shutdown).await }
                });
                if !started {
                    log::warn!("Panel sweep tick skipped: previous sweep still running");
                }
            }
            // One due guild per iteration: the loop re-enters select! after
            // each refresh, so a burst of due panels can't starve shutdown or
            // signal handling (F1). Remaining due guilds re-fire immediately
            // (their deadline is already past), interleaved with the other arms.
            _ = tokio::time::sleep_until(wake), if deadline.is_some() => {
                if let Some((guild_id, target)) = queue.take_one_due_refresh(Instant::now()) {
                    match refresh_guild(&db, &cache_http, guild_id, target).await {
                        Ok(fate) => log::debug!("Panel refresh for guild {guild_id}: {fate:?}"),
                        Err(error) => {
                            log::error!("Panel refresh failed (guild={guild_id}): {error:#}");
                        }
                    }
                }
            }
        }
    }
    sweep_slot.shutdown().await;
    log::info!("Panel updater stopped");
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::ActiveModelTrait;

    use crate::domain::test_support::{fresh_db, insert_guild, now};

    // --- debounce queue (F29) ---

    #[test]
    fn first_signal_fixes_the_deadline_and_later_ones_coalesce() {
        let mut queue = DebounceQueue::new(Duration::from_secs(5));
        let start = Instant::now();

        queue.signal(1, start);
        let deadline = queue.next_deadline().expect("deadline set");
        assert_eq!(deadline, start + Duration::from_secs(5));

        // A later signal for the same guild must NOT push the deadline out —
        // a steady award stream still refreshes once per window.
        queue.signal(1, start + Duration::from_secs(3));
        assert_eq!(queue.next_deadline(), Some(deadline));
    }

    #[test]
    fn next_deadline_is_the_earliest_across_guilds() {
        let mut queue = DebounceQueue::new(Duration::from_secs(5));
        let start = Instant::now();
        queue.signal(1, start + Duration::from_secs(2));
        queue.signal(2, start);
        assert_eq!(queue.next_deadline(), Some(start + Duration::from_secs(5)));
    }

    #[test]
    fn take_one_due_returns_the_single_earliest_due_guild() {
        // The run loop drains due guilds ONE per select-iteration so it can
        // keep polling shutdown/signals between refreshes (F1) instead of
        // blocking on the whole batch. take_one_due returns the earliest-due
        // guild and removes only it.
        let mut queue = DebounceQueue::new(Duration::from_secs(5));
        let start = Instant::now();
        queue.signal(1, start); // deadline +5s
        queue.signal(2, start + Duration::from_secs(1)); // deadline +6s

        // Nothing due before the first deadline.
        assert_eq!(queue.take_one_due(start + Duration::from_secs(4)), None);
        // At +5s only guild 1 is due, and only it is removed.
        assert_eq!(queue.take_one_due(start + Duration::from_secs(5)), Some(1));
        assert_eq!(queue.take_one_due(start + Duration::from_secs(5)), None);
        assert_eq!(queue.next_deadline(), Some(start + Duration::from_secs(6)));
        // Guild 2 becomes due at +6s.
        assert_eq!(queue.take_one_due(start + Duration::from_secs(6)), Some(2));
        assert_eq!(queue.next_deadline(), None);
    }

    #[test]
    fn take_one_due_drains_a_simultaneous_batch_one_at_a_time() {
        let mut queue = DebounceQueue::new(Duration::from_secs(5));
        let start = Instant::now();
        for g in [1, 2, 3] {
            queue.signal(g, start);
        }
        let now = start + Duration::from_secs(5);
        let mut drained = vec![
            queue.take_one_due(now).unwrap(),
            queue.take_one_due(now).unwrap(),
            queue.take_one_due(now).unwrap(),
        ];
        drained.sort();
        assert_eq!(drained, vec![1, 2, 3], "all three eventually drained");
        assert_eq!(queue.take_one_due(now), None);
    }

    #[test]
    fn signal_after_take_one_due_schedules_a_fresh_deadline() {
        let mut queue = DebounceQueue::new(Duration::from_secs(5));
        let start = Instant::now();
        queue.signal(1, start);
        queue.take_one_due(start + Duration::from_secs(6));
        queue.signal(1, start + Duration::from_secs(6));
        assert_eq!(queue.next_deadline(), Some(start + Duration::from_secs(11)));
    }

    #[test]
    fn debounce_merges_user_and_role_updates_without_moving_deadline() {
        let start = Instant::now();
        let mut queue = DebounceQueue::new(Duration::from_secs(5));
        queue.signal_target(1, BoardTarget::Users, start);
        queue.signal_target(1, BoardTarget::Roles, start + Duration::from_secs(2));
        assert_eq!(queue.next_deadline(), Some(start + Duration::from_secs(5)));
        assert_eq!(
            queue.take_one_due_refresh(start + Duration::from_secs(5)),
            Some((1, BoardTarget::All))
        );
    }

    // --- persistence (sqlite::memory:) ---

    #[tokio::test]
    async fn save_panel_inserts_and_auto_registers_the_guild_row() {
        let db = fresh_db().await;

        save_panel(&db, 1, 100, 200).await.expect("save");

        let guild = guilds::Entity::find_by_id(1).one(&db).await.expect("query");
        assert!(guild.is_some(), "guild row auto-registered for the FK");

        let panel = get_panel(&db, 1).await.expect("get").expect("row");
        assert_eq!((panel.channel_id, panel.message_id), (100, 200));
    }

    #[tokio::test]
    async fn save_panel_does_not_clobber_an_existing_guild_row() {
        let db = fresh_db().await;
        insert_guild(&db, 1).await; // is_safe = true
        save_panel(&db, 1, 100, 200).await.expect("save");
        let guild = guilds::Entity::find_by_id(1)
            .one(&db)
            .await
            .expect("query")
            .expect("row");
        assert!(
            guild.is_safe,
            "upsert must not overwrite the existing guild row"
        );
    }

    #[tokio::test]
    async fn save_panel_replaces_the_previous_record_one_panel_per_guild() {
        let db = fresh_db().await;
        save_panel(&db, 1, 100, 200).await.expect("first save");
        save_panel(&db, 1, 111, 222).await.expect("second save");

        let panels = all_panels(&db).await.expect("list");
        assert_eq!(panels.len(), 1, "one panel per guild (PK upsert)");
        assert_eq!((panels[0].channel_id, panels[0].message_id), (111, 222));
    }

    #[tokio::test]
    async fn remove_panel_reports_whether_a_record_existed() {
        let db = fresh_db().await;
        save_panel(&db, 1, 100, 200).await.expect("save");

        assert!(
            remove_panel(&db, 1).await.expect("remove"),
            "record existed"
        );
        assert!(
            !remove_panel(&db, 1).await.expect("remove again"),
            "already gone"
        );
        assert!(get_panel(&db, 1).await.expect("get").is_none());
    }

    #[tokio::test]
    async fn all_panels_lists_records_in_guild_order() {
        let db = fresh_db().await;
        save_panel(&db, 7, 1, 1).await.expect("save");
        save_panel(&db, 3, 2, 2).await.expect("save");

        let panels = all_panels(&db).await.expect("list");
        let ids: Vec<i64> = panels.iter().map(|panel| panel.guild_id).collect();
        assert_eq!(ids, vec![3, 7]);
    }

    #[tokio::test]
    async fn save_panel_kind_persists_role_board_and_replaces_kind() {
        let db = fresh_db().await;
        save_panel_kind(&db, 1, 100, 200, "roles").await.unwrap();
        assert_eq!(get_panel(&db, 1).await.unwrap().unwrap().kind, "roles");
        save_panel(&db, 1, 101, 201).await.unwrap();
        assert_eq!(get_panel(&db, 1).await.unwrap().unwrap().kind, "users");
    }

    async fn insert_stale_panel(db: &DatabaseConnection, guild_id: i64) {
        insert_guild(db, guild_id).await;
        let past = now() - chrono::Duration::days(30);
        leaderboard_panels::ActiveModel {
            guild_id: Set(guild_id),
            channel_id: Set(100),
            message_id: Set(200),
            kind: Set("users".to_owned()),
            created_at: Set(past),
            updated_at: Set(past),
        }
        .insert(db)
        .await
        .expect("insert panel");
    }

    #[tokio::test]
    async fn touch_panel_bumps_updated_at_and_ignores_missing_rows() {
        let db = fresh_db().await;
        insert_stale_panel(&db, 1).await;
        let before = get_panel(&db, 1)
            .await
            .expect("get")
            .expect("row")
            .updated_at;

        touch_panel(&db, 1).await.expect("touch");
        let after = get_panel(&db, 1)
            .await
            .expect("get")
            .expect("row")
            .updated_at;
        assert!(
            after > before,
            "updated_at must record the successful render"
        );

        // A guild without a panel is a no-op, not an error.
        touch_panel(&db, 999).await.expect("touch missing row");
    }

    // --- conditional delete (stale-refresh guard) ---

    #[tokio::test]
    async fn remove_panel_if_message_only_deletes_the_matching_record() {
        let db = fresh_db().await;
        save_panel(&db, 1, 100, 200).await.expect("save");

        // A stale message id (the record was replaced) must not delete.
        assert!(
            !remove_panel_if_message(&db, 1, 999)
                .await
                .expect("mismatch"),
            "mismatched message_id must leave the record alone"
        );
        assert!(get_panel(&db, 1).await.expect("get").is_some());

        // The matching message id does delete.
        assert!(remove_panel_if_message(&db, 1, 200).await.expect("match"));
        assert!(get_panel(&db, 1).await.expect("get").is_none());
    }

    // --- settle_refresh (F31/F32 record lifecycle) ---

    #[tokio::test]
    async fn successful_refresh_touches_the_record() {
        let db = fresh_db().await;
        insert_stale_panel(&db, 1).await;
        let panel = get_panel(&db, 1).await.expect("get").expect("row");
        let before = panel.updated_at;

        let fate = settle_refresh(&db, &panel, Ok(())).await.expect("settle");
        assert_eq!(fate, PanelFate::Updated);
        let after = get_panel(&db, 1)
            .await
            .expect("get")
            .expect("row")
            .updated_at;
        assert!(after > before);
    }

    #[tokio::test]
    async fn dead_target_removes_the_record_f32() {
        let db = fresh_db().await;
        insert_stale_panel(&db, 1).await;
        let panel = get_panel(&db, 1).await.expect("get").expect("row");

        let fate = settle_refresh(&db, &panel, Err(EditFailure::DeadTarget))
            .await
            .expect("settle");
        assert_eq!(fate, PanelFate::RemovedDead);
        assert!(
            get_panel(&db, 1).await.expect("get").is_none(),
            "stale record must be swept away"
        );
    }

    #[tokio::test]
    async fn dead_target_on_a_replaced_record_keeps_the_fresh_panel() {
        let db = fresh_db().await;
        insert_stale_panel(&db, 1).await; // (channel 100, message 200)
        let stale = get_panel(&db, 1).await.expect("get").expect("row");

        // Concurrent `/panel create` replaced the record while a refresh of
        // the OLD message (about to 404) was in flight.
        save_panel(&db, 1, 111, 222).await.expect("replace");

        let fate = settle_refresh(&db, &stale, Err(EditFailure::DeadTarget))
            .await
            .expect("settle");
        assert_eq!(fate, PanelFate::Superseded);
        let fresh = get_panel(&db, 1).await.expect("get").expect("row");
        assert_eq!(
            (fresh.channel_id, fresh.message_id),
            (111, 222),
            "the freshly created panel record must survive a stale 404"
        );
    }

    #[tokio::test]
    async fn transient_failure_keeps_the_record_untouched() {
        let db = fresh_db().await;
        insert_stale_panel(&db, 1).await;
        let panel = get_panel(&db, 1).await.expect("get").expect("row");
        let before = panel.updated_at;

        let fate = settle_refresh(&db, &panel, Err(EditFailure::Transient))
            .await
            .expect("settle");
        assert_eq!(fate, PanelFate::KeptAfterError);
        let row = get_panel(&db, 1).await.expect("get").expect("row");
        assert_eq!(
            row.updated_at, before,
            "no touch on failure — retried next time"
        );
    }

    // --- sweep slot (sweeps must not block the signal loop) ---

    #[tokio::test]
    async fn sweep_slot_runs_one_sweep_at_a_time_and_skips_overlapping_ticks() {
        let mut slot = SweepSlot::new();
        assert!(!slot.busy(), "fresh slot is idle");

        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        assert!(slot.try_start(async move {
            let _ = release_rx.await;
            let _ = done_tx.send(());
        }));
        assert!(slot.busy(), "sweep is in flight");

        // A tick landing mid-sweep must be skipped, not queued.
        assert!(
            !slot.try_start(async {}),
            "overlapping sweep must be refused"
        );

        // Once the sweep finishes, the next tick starts a new one.
        release_tx.send(()).expect("release the sweep");
        done_rx.await.expect("sweep completed");
        while slot.busy() {
            tokio::task::yield_now().await;
        }
        assert!(
            slot.try_start(async {}),
            "slot is reusable after completion"
        );
        slot.shutdown().await;
    }

    #[tokio::test]
    async fn sweep_slot_shutdown_aborts_an_in_flight_sweep() {
        let mut slot = SweepSlot::new();
        // A sweep that would never finish on its own (e.g. channel-closed
        // shutdown where the watch flag never flips).
        assert!(slot.try_start(std::future::pending()));
        assert!(slot.busy());

        slot.shutdown().await; // must abort and return, not hang
        assert!(!slot.busy(), "slot drained after shutdown");
    }

    // --- signal handle ---

    #[tokio::test]
    async fn notify_delivers_guild_ids_and_survives_a_closed_channel() {
        let (signal, mut rx) = signal_channel();
        signal.notify(42);
        assert_eq!(
            rx.recv().await,
            Some(RefreshRequest {
                guild_id: 42,
                target: BoardTarget::Users
            })
        );
        signal.notify_roles(42);
        assert_eq!(
            rx.recv().await,
            Some(RefreshRequest {
                guild_id: 42,
                target: BoardTarget::Roles
            })
        );

        drop(rx);
        signal.notify(43); // must not panic — only logs
    }
}
