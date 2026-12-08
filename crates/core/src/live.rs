//! Keeps a [`SessionStore`] current against the local daemon: subscribe,
//! seed, stream events, and reconnect with exponential backoff.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use pohunek_client::Subscription;
use pohunek_client::protocol::{Event, SubscriptionChannel, event};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout_at;
use tracing::{info, warn};

use crate::attention_isolation::{
    IsolationSupport, apply_isolation, disagreements, isolating_ancestors,
};
use crate::config::{DaemonConfig, HostConfig};
use crate::connect::{attention_isolation_supported, fetch_seed, socket_for_host, subscribe};
use crate::discovery::DiscoveredHost;
use crate::error::CoreError;
use crate::group_key::GroupNameProblem;
use crate::model::{Applied, SessionStore};
use crate::routes::set_route;
use crate::session::{SessionKey, SessionRow};
use crate::sub_sessions::Lineage;
use pohunek_client::LOCAL_HOST;
use pohunek_client::protocol::SessionInfo;

/// What the sidebar should show next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveUpdate {
    /// The store is seeded and the event stream is attached. `isolation` is
    /// whether this connection's daemon honours the attention isolation flag;
    /// the rows of every following [`LiveUpdate::Sessions`] already apply it.
    Connected { isolation: IsolationSupport },
    /// The full current session list, ordered by session id; sent only when it
    /// differs from the previous one.
    Sessions(Vec<SessionRow>),
    /// The daemon connection is down; `attempt` counts consecutive failures.
    /// `code` is the daemon's protocol error code when it refused the
    /// connection with one.
    Reconnecting {
        attempt: u32,
        reason: String,
        code: Option<String>,
    },
    /// The host is no longer followed because discovery stopped listing it;
    /// `reason` is shown as its status. Never sent by [`run_live`].
    Lost { reason: String },
}

type EventMessage = Result<Event, CoreError>;

/// Aborts the event reader when a connection cycle ends.
struct ReaderGuard(JoinHandle<()>);

impl Drop for ReaderGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The daemon one [`run_live`] loop follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveHost {
    /// `local`, or the configured target verbatim: the session keys' host and
    /// the route handed to the client.
    pub target: String,
    /// Sanitized name shown on the rows of a remote host; `None` for local.
    pub label: Option<String>,
}

impl LiveHost {
    pub fn local() -> Self {
        Self {
            target: LOCAL_HOST.to_owned(),
            label: None,
        }
    }

    /// A discovered peer: followed under its port-free key, dialled through
    /// the registered route.
    pub fn discovered(host: &DiscoveredHost) -> Self {
        set_route(&host.key, &host.route);
        Self {
            target: host.key.clone(),
            label: Some(host.label.clone()),
        }
    }

    pub fn remote(host: &HostConfig) -> Self {
        Self {
            target: host.target.clone(),
            label: Some(host.display_label()),
        }
    }
}

/// Runs for the life of the process: connects, keeps the list current through
/// `publish`, and reconnects after every failure or closed stream. Hosts are
/// independent: each runs its own loop with its own seed, stream, re-seed
/// timer and backoff.
pub async fn run_live(
    host: &LiveHost,
    config: &DaemonConfig,
    idle_threshold: Duration,
    group_name_max_bytes: usize,
    mut publish: impl FnMut(LiveUpdate),
) {
    let mut cycle: u64 = 0;
    let mut failures: u32 = 0;
    loop {
        cycle += 1;
        let attempt = failures + 1;
        info!(cycle, attempt, host = %host.target, "connecting to the daemon");
        let mut store = SessionStore::new(host.target.clone());
        let mut established_at = None;
        let error = run_cycle(
            host,
            config,
            idle_threshold,
            group_name_max_bytes,
            &mut store,
            &mut established_at,
            &mut publish,
        )
        .await;
        let report = store.take_report();
        if let Some(since) = established_at {
            // A connection that dropped soon after it was established keeps
            // the backoff growing, so a flapping daemon is not hit at the
            // initial interval forever.
            if since.elapsed() >= config.reconnect_max() {
                failures = 0;
            }
            warn!(cycle, attempt, host = %host.target, outcome = "disconnected", error = %error, report = ?report,
                "daemon connection lost");
        } else {
            warn!(cycle, attempt, host = %host.target, outcome = "failed", error = %error, "daemon connection failed");
        }
        failures += 1;
        publish(LiveUpdate::Reconnecting {
            attempt: failures,
            reason: error.to_string(),
            code: error.protocol_code().map(str::to_owned),
        });
        let delay = backoff(config, failures);
        info!(
            cycle,
            next_attempt = failures,
            delay_ms = delay.as_millis() as u64,
            "waiting before reconnecting"
        );
        tokio::time::sleep(delay).await;
    }
}

/// Wait before retry number `failures` (1-based): the initial wait doubled per
/// earlier failure, capped at the configured maximum.
fn backoff(config: &DaemonConfig, failures: u32) -> Duration {
    let shift = failures.saturating_sub(1).min(32);
    let millis = config
        .reconnect_initial_ms
        .saturating_mul(1u64 << shift)
        .min(config.reconnect_max_ms);
    Duration::from_millis(millis)
}

/// One connection: subscribe first so no event is lost, seed, apply what was
/// buffered meanwhile, then stream. Only returns with the reason it ended.
async fn run_cycle(
    host: &LiveHost,
    config: &DaemonConfig,
    idle_threshold: Duration,
    group_name_max_bytes: usize,
    store: &mut SessionStore,
    established_at: &mut Option<Instant>,
    publish: &mut impl FnMut(LiveUpdate),
) -> CoreError {
    match cycle_inner(
        host,
        config,
        idle_threshold,
        group_name_max_bytes,
        store,
        established_at,
        publish,
    )
    .await
    {
        Ok(never) => match never {},
        Err(err) => err,
    }
}

async fn cycle_inner(
    host: &LiveHost,
    config: &DaemonConfig,
    idle_threshold: Duration,
    group_name_max_bytes: usize,
    store: &mut SessionStore,
    established_at: &mut Option<Instant>,
    publish: &mut impl FnMut(LiveUpdate),
) -> Result<std::convert::Infallible, CoreError> {
    let socket = socket_for_host(&host.target)?;
    let subscription = subscribe(&host.target, &socket, config).await?;
    let (sender, mut events) = mpsc::unbounded_channel();
    let _reader = ReaderGuard(tokio::spawn(read_events(subscription, sender)));

    // Read once per connection: a daemon upgrade always reconnects.
    let isolation = match attention_isolation_supported(&host.target, &socket, config).await {
        Ok(true) => IsolationSupport::Supported,
        Ok(false) => IsolationSupport::Unsupported,
        Err(err) => {
            warn!(host = %host.target, error = %err,
                "cannot read the attention isolation capability; isolation is off for this connection");
            IsolationSupport::Unknown
        }
    };
    info!(host = %host.target, isolation = ?isolation, "attention isolation capability");

    let seed = fetch_seed(&host.target, &socket, config).await?;
    info!(
        host = %host.target,
        sessions = seed.sessions.len(),
        notifications = seed.notifications.len(),
        "seeded from the daemon"
    );
    check_seed_isolation(&host.target, &seed.sessions, isolation);
    store.apply_seed(seed.sessions, seed.notifications);
    // A notice buffered behind the seed makes the loop re-seed at once.
    let mut pending = drain(&host.target, store, &mut events)?;
    *established_at = Some(Instant::now());
    info!(host = %host.target, "daemon connection established");
    let mut shown = rows(host, store, idle_threshold, group_name_max_bytes, isolation);
    log_rejected_group_values(&host.target, &[], &shown);
    publish(LiveUpdate::Connected { isolation });
    publish(LiveUpdate::Sessions(shown.clone()));

    let interval = config.reseed_interval();
    let mut next_reseed = reseed_deadline(pending, interval);
    loop {
        // The idle timer exists only while some session waits on the idle
        // threshold; otherwise the loop wakes for the next event or re-seed.
        let idle_deadline = store.next_idle_deadline(Instant::now(), idle_threshold);
        let applied = tokio::select! {
            received = timeout_at(next_reseed, events.recv()) => match received {
                Ok(message) => {
                    let event = message.ok_or(CoreError::StreamClosed)??;
                    match lag_notice(&event) {
                        // A notice stands for the events it replaces, so it is
                        // never applied to the store itself.
                        Some(trigger) => {
                            log_lag_notice(&host.target, trigger);
                            let reseeded =
                                reseed(host, config, &socket, store, &mut events, isolation, trigger)
                                    .await?;
                            pending = reseeded.again;
                            next_reseed = reseed_deadline(pending, interval);
                            reseeded.changed
                        }
                        None => store.apply_event(&event) == Applied::Applied,
                    }
                }
                Err(_elapsed) => {
                    // Events arriving during the fetch wait in the channel and
                    // are applied after the seed, as on connect.
                    let trigger = pending.take().unwrap_or(ReseedTrigger::Periodic);
                    let reseeded =
                        reseed(host, config, &socket, store, &mut events, isolation, trigger)
                            .await?;
                    pending = reseeded.again;
                    next_reseed = reseed_deadline(pending, interval);
                    reseeded.changed
                }
            },
            () = idle_deadline_reached(idle_deadline) => true,
        };
        if applied {
            let current = rows(host, store, idle_threshold, group_name_max_bytes, isolation);
            if current != shown {
                log_rejected_group_values(&host.target, &shown, &current);
                shown = current;
                publish(LiveUpdate::Sessions(shown.clone()));
            }
        }
    }
}

/// Why the loop re-seeds; a lag notice carries the daemon's payload when it
/// decodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReseedTrigger {
    /// The `daemon.reseed_interval_secs` fallback.
    Periodic,
    /// The daemon dropped events for this subscriber. A `None` field means the
    /// payload did not decode; the re-seed runs anyway.
    Lagged {
        channel: Option<SubscriptionChannel>,
        skipped: Option<u64>,
    },
}

impl ReseedTrigger {
    /// The trigger's log fields: its kind, and the lag payload's channel and
    /// skipped count when it carries a decoded one.
    fn fields(self) -> (&'static str, Option<SubscriptionChannel>, Option<u64>) {
        match self {
            Self::Periodic => ("periodic", None, None),
            Self::Lagged { channel, skipped } => ("lagged", channel, skipped),
        }
    }
}

/// The lag notice in `event`, if it is one; the fields are `None` when the
/// payload does not decode, and the caller still re-seeds.
fn lag_notice(event: &Event) -> Option<ReseedTrigger> {
    if event.event() != event::SUBSCRIPTION_LAGGED {
        return None;
    }
    Some(match event.subscription_lagged() {
        Some(lagged) => ReseedTrigger::Lagged {
            channel: Some(lagged.channel),
            skipped: Some(lagged.skipped),
        },
        None => ReseedTrigger::Lagged {
            channel: None,
            skipped: None,
        },
    })
}

/// Logs the daemon's lag notice with the payload it carried; the caller
/// re-seeds. No session id or other payload value is logged.
fn log_lag_notice(host: &str, trigger: ReseedTrigger) {
    let (_, channel, skipped) = trigger.fields();
    warn!(host, channel = ?channel, skipped = ?skipped, "event subscription lagged");
}

/// The next re-seed runs at once after a notice buffered during a fetch,
/// otherwise one interval from now.
fn reseed_deadline(pending: Option<ReseedTrigger>, interval: Duration) -> tokio::time::Instant {
    let now = tokio::time::Instant::now();
    match pending {
        Some(_) => now,
        None => now + interval,
    }
}

/// Applies the buffered events until the channel is empty, stopping at a lag
/// notice, which it logs and returns; the events behind it stay buffered for
/// the re-seed the notice calls for.
fn drain(
    host: &str,
    store: &mut SessionStore,
    events: &mut mpsc::UnboundedReceiver<EventMessage>,
) -> Result<Option<ReseedTrigger>, CoreError> {
    while let Ok(message) = events.try_recv() {
        let event = message?;
        if let Some(trigger) = lag_notice(&event) {
            log_lag_notice(host, trigger);
            return Ok(Some(trigger));
        }
        store.apply_event(&event);
    }
    Ok(None)
}

/// What a re-seed did.
struct Reseeded {
    /// The store may have changed, so the rows need recomputing.
    changed: bool,
    /// A notice that arrived during the fetch: the seed just applied may
    /// predate the gap it reports, so the loop re-seeds once more.
    again: Option<ReseedTrigger>,
}

/// Re-reads the seed and reconciles the store with it, then applies the events
/// buffered meanwhile. A failed fetch is logged and leaves the store and the
/// subscription untouched. An error means the event stream failed.
async fn reseed(
    host: &LiveHost,
    config: &DaemonConfig,
    socket: &std::path::Path,
    store: &mut SessionStore,
    events: &mut mpsc::UnboundedReceiver<EventMessage>,
    isolation: IsolationSupport,
    trigger: ReseedTrigger,
) -> Result<Reseeded, CoreError> {
    let (kind, channel, skipped) = trigger.fields();
    let seed = match fetch_seed(&host.target, socket, config).await {
        Ok(seed) => seed,
        Err(err) => {
            warn!(
                host = %host.target,
                trigger = kind,
                channel = ?channel,
                skipped = ?skipped,
                error = %err,
                "re-seed failed, retrying at the next interval"
            );
            return Ok(Reseeded {
                changed: false,
                again: None,
            });
        }
    };
    let sessions = seed.sessions.len();
    check_seed_isolation(&host.target, &seed.sessions, isolation);
    let change = store.apply_seed(seed.sessions, seed.notifications);
    let again = drain(&host.target, store, events)?;
    if change.is_empty() {
        info!(
            host = %host.target,
            trigger = kind,
            channel = ?channel,
            skipped = ?skipped,
            sessions,
            "re-seed found no difference"
        );
    } else {
        warn!(
            host = %host.target,
            trigger = kind,
            channel = ?channel,
            skipped = ?skipped,
            sessions,
            added = change.added,
            removed = change.removed,
            changed = change.changed,
            attention = change.attention,
            "re-seed corrected the session list"
        );
    }
    Ok(Reseeded {
        changed: true,
        again,
    })
}

/// Compares the daemon's `attention_isolated_by` on a seeded list with the
/// companion's own walk over the same list and warns with the number of
/// sessions they disagree on. Only for a daemon that honours the flag, which
/// annotates every isolated session; no session id or metadata value is
/// logged.
fn check_seed_isolation(host: &str, sessions: &[SessionInfo], isolation: IsolationSupport) {
    if !isolation.is_supported() {
        return;
    }
    let daemon: HashMap<String, String> = sessions
        .iter()
        .filter_map(|info| {
            let by = info.attention_isolated_by.as_ref()?;
            Some((info.id.0.clone(), by.0.clone()))
        })
        .collect();
    let lineages: Vec<(&str, Lineage)> = sessions
        .iter()
        .map(|info| (info.id.0.as_str(), Lineage::from_info(info)))
        .collect();
    let walk = isolating_ancestors(
        lineages.iter().map(|(id, lineage)| (*id, lineage)),
        isolation,
    );
    let disagreeing = disagreements(&daemon, &walk);
    if disagreeing > 0 {
        warn!(
            host,
            sessions = sessions.len(),
            disagreeing,
            daemon_isolated = daemon.len(),
            companion_isolated = walk.len(),
            "attention isolation of the seeded list differs from the daemon's"
        );
    }
}

/// Forwards the subscription's events; the final message is the reason the
/// stream ended.
async fn read_events(mut subscription: Subscription, sender: mpsc::UnboundedSender<EventMessage>) {
    loop {
        let message = match subscription.next_event().await {
            Ok(Some(event)) => Ok(event),
            Ok(None) => Err(CoreError::StreamClosed),
            Err(err) => Err(err.into()),
        };
        let last = message.is_err();
        if sender.send(message).is_err() || last {
            return;
        }
    }
}

/// Completes at `deadline`; never completes without one.
async fn idle_deadline_reached(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
        None => std::future::pending().await,
    }
}

/// Warns once per session and reason about a `companion.group` value that is
/// treated as absent. The value itself is never logged.
fn log_rejected_group_values(host: &str, before: &[SessionRow], after: &[SessionRow]) {
    let previous: HashMap<&SessionKey, GroupNameProblem> = before
        .iter()
        .filter_map(|row| Some((&row.key, row.group_problem?)))
        .collect();
    for row in after {
        let Some(problem) = row.group_problem else {
            continue;
        };
        if previous.get(&row.key) != Some(&problem) {
            warn!(
                host,
                session = %row.key.session_id,
                reason = problem.code(),
                "companion.group value ignored"
            );
        }
    }
}

/// The host's rows, ordered by session id, with each isolated session's
/// nearest flagged ancestor set.
fn rows(
    host: &LiveHost,
    store: &SessionStore,
    idle_threshold: Duration,
    group_name_max_bytes: usize,
    isolation: IsolationSupport,
) -> Vec<SessionRow> {
    let now = Instant::now();
    let mut rows: Vec<SessionRow> = store
        .sessions_with_state(now, idle_threshold)
        .map(|(_, info, owner_state)| {
            let waiting_since = store.waiting_since(&info.id);
            let known_label = info
                .project_id
                .as_deref()
                .and_then(|id| store.project_label(id));
            SessionRow::from_host(
                &host.target,
                host.label.as_deref(),
                info.clone(),
                owner_state,
                waiting_since,
                known_label,
                group_name_max_bytes,
            )
        })
        .collect();
    rows.sort_by(|a, b| a.key.session_id.cmp(&b.key.session_id));
    apply_isolation(&mut rows, isolation);
    rows
}

#[cfg(test)]
mod tests {
    use pohunek_client::protocol::{ProtocolVersion, SessionId};
    use serde_json::{Value, json};

    use super::*;

    fn event(name: &str, payload: Value) -> Event {
        Event::new(ProtocolVersion::new(4).expect("version"), name, payload).expect("event fixture")
    }

    fn lag(channel: &str, skipped: u64) -> Event {
        event(
            event::SUBSCRIPTION_LAGGED,
            json!({"channel": channel, "skipped": skipped}),
        )
    }

    fn session_created(id: &str) -> Event {
        event(
            event::SESSION_CREATED,
            json!({
                "session": {
                    "id": id,
                    "capabilities": {"resume": false, "fork": false},
                    "agent": "claude",
                    "agent_base": "claude",
                    "cwd": "/tmp",
                    "pid": 1,
                    "runtime": {
                        "state": "live",
                        "runtime_generation": "1",
                        "worker_instance_id": "w-1",
                    },
                    "cols": 80,
                    "rows": 24,
                    "state": "running",
                    "state_source": "screen",
                    "created_at": "2026-01-01T00:00:00Z",
                    "updated_at": "2026-01-01T00:00:00Z",
                }
            }),
        )
    }

    #[test]
    fn lag_notice_carries_the_payload_and_survives_an_undecodable_one() {
        assert_eq!(
            lag_notice(&lag("session", 5)),
            Some(ReseedTrigger::Lagged {
                channel: Some(SubscriptionChannel::Session),
                skipped: Some(5),
            })
        );
        assert_eq!(
            lag_notice(&lag("bogus", 2)),
            Some(ReseedTrigger::Lagged {
                channel: Some(SubscriptionChannel::Unknown),
                skipped: Some(2),
            })
        );
        assert_eq!(
            lag_notice(&event(event::SUBSCRIPTION_LAGGED, json!({}))),
            Some(ReseedTrigger::Lagged {
                channel: None,
                skipped: None,
            })
        );
        assert_eq!(lag_notice(&session_created("s-1")), None);
    }

    #[test]
    fn drain_stops_at_a_lag_notice_and_keeps_the_events_behind_it() {
        let mut store = SessionStore::default();
        let (sender, mut events) = mpsc::unbounded_channel();
        sender.send(Ok(session_created("s-1"))).expect("send");
        sender.send(Ok(lag("notification", 3))).expect("send");
        sender.send(Ok(session_created("s-2"))).expect("send");

        assert_eq!(
            drain("local", &mut store, &mut events).expect("drain"),
            Some(ReseedTrigger::Lagged {
                channel: Some(SubscriptionChannel::Notification),
                skipped: Some(3),
            })
        );
        assert!(store.session(&SessionId("s-1".to_owned())).is_some());
        assert!(store.session(&SessionId("s-2".to_owned())).is_none());

        assert_eq!(
            drain("local", &mut store, &mut events).expect("drain"),
            None
        );
        assert!(store.session(&SessionId("s-2".to_owned())).is_some());
    }
}
