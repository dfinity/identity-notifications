//! Notify Internet Identity users from a Rust canister.
//!
//! One call to send; the library owns the ids, the batching, the retries, the
//! content Internet Identity pulls back, and the delivery metrics.
//!
//! ```ignore
//! use candid::Principal;
//! use ic_cdk::api::msg_caller;
//! use ic_cdk::update;
//! use identity_notifications as notifications;
//! use notifications::Notification;
//!
//! notifications::endpoints!();
//!
//! #[update]
//! fn send_message(to: Principal, text: String) {
//!     let from = msg_caller();
//!     // ... store the message ...
//!     notifications::send(
//!         to,
//!         Notification {
//!             title: "New message".into(),
//!             body: Some(text),
//!             url: Some(format!("/chats/{from}")),
//!             key: Some(format!("chat-{from}")),
//!             ..Default::default()
//!         },
//!     );
//! }
//! ```
//!
//! Configured by environment variables: `notification_sender`,
//! `notification_origin`, and optionally `notification_derivation_origin` and
//! `notification_capacity_mb`.

pub mod internal;
pub mod types;

use candid::Principal;
use ic_cdk::api::{msg_caller, msg_caller_info_data, msg_caller_info_signer, time};
use ic_cdk::call::Call;
use ic_cdk_timers::{clear_timer, set_timer, TimerId};
use ic_stable_structures::memory_manager::MemoryManager;
use ic_stable_structures::DefaultMemoryImpl;
use internal::config::{self, Config};
use internal::flush::{self, Outcome};
use internal::ids;
use internal::ii;
use internal::input::{self, Normalized};
pub use internal::store::Memories;
use internal::store::{Entry, Event, Occurrence, Store};
use std::cell::{Cell, RefCell};
use std::time::Duration;
pub use types::{
    Bucket, Content, Counts, ErrorKind, ErrorSeen, Funnel, Metrics, Misconfigured,
    MisconfiguredSince, Notification, NotificationId, SenderInfo, Urgency, Value,
};

/// How long sends accumulate before one call carries them. Urgency decides
/// lane order, not call timing, so everything waits for it.
const COALESCE: Duration = Duration::from_secs(2);

thread_local! {
    /// Everything durable is in stable memory; what is here is the handle to
    /// it, plus two flags that only matter within one execution round.
    static STORE: RefCell<Option<Store>> = const { RefCell::new(None) };
    static SENDER: RefCell<Option<Principal>> = const { RefCell::new(None) };
    /// The wake-up that is set, and when it fires, so a nearer one can take
    /// its place.
    static ARMED: RefCell<Option<(TimerId, u64)>> = const { RefCell::new(None) };
    static FLUSHING: RefCell<bool> = const { RefCell::new(false) };
    /// What the app handed `init` to hear about errors.
    static ON_ERROR: Cell<Option<fn(&ErrorSeen)>> = const { Cell::new(None) };
    /// A timer is set to hand the waiting errors to `ON_ERROR`.
    static IS_REPORTING: Cell<bool> = const { Cell::new(false) };
}

/// Hands the library the stable memories it keeps everything in, and
/// optionally a function to call with each error as it is seen.
///
/// Call it from `#[init]` **and** `#[post_upgrade]`. Nothing is serialised or
/// restored on upgrade: the maps are already where they were. Where `state`
/// holds no storage format, as on a fresh install or the first upgrade from
/// 0.1.x, the other three memories are started empty without being read.
///
/// ```ignore
/// use ic_cdk::{init, post_upgrade};
/// use ic_stable_structures::memory_manager::MemoryManager;
///
/// thread_local! {
///     static MEMORIES: RefCell<MemoryManager<DefaultMemoryImpl>> =
///         RefCell::new(MemoryManager::init(DefaultMemoryImpl::default()));
/// }
///
/// #[init]
/// #[post_upgrade]
/// fn init() {
///     MEMORIES.with_borrow(|manager| {
///         notifications::init(
///             manager,
///             Memories {
///                 entries: MemoryId::new(10),
///                 content: MemoryId::new(11),
///                 metrics: MemoryId::new(12),
///                 state: MemoryId::new(13),
///                 pauses: MemoryId::new(14),
///             },
///             None,
///         )
///     });
/// }
/// ```
///
/// `on_error` is called from the library's own timer, never inside [`send`],
/// so a trap in it cannot roll back the app's call; it loses the reports
/// handed to it with it and nothing else. At most 100 reports wait for it, and
/// past that new ones are counted and kept in [`metrics`] but not reported.
pub fn init(
    manager: &MemoryManager<DefaultMemoryImpl>,
    memories: Memories,
    on_error: Option<fn(&ErrorSeen)>,
) {
    ON_ERROR.set(on_error);
    STORE.set(Some(Store::new(manager, memories, time())));

    // A timer does not survive an upgrade, so an outbox that did needs one.
    // A fresh install has nothing queued, which arming answers with no timer.
    arm();
}

fn with_store<T>(f: impl FnOnce(&mut Store) -> T) -> Option<T> {
    STORE.with_borrow_mut(|store| store.as_mut().map(f))
}

/// Sends a notification, or updates the one this recipient's `key` already
/// names.
///
/// Never traps and never awaits, so it cannot fail the call it is made from.
/// Input it cannot use as given is fixed, and the notification goes out; see
/// [`Notification`] for each field's limits. What was fixed, and what goes
/// wrong afterwards, shows up in [`metrics`].
pub fn send(recipient: Principal, notification: Notification) {
    let now = time();
    let config = configured();
    let origin = config.as_ref().map_or("", |config| config.origin.as_str());
    let key = notification.key.clone();
    let Normalized {
        notification,
        lifetime,
        delay,
        issues,
    } = input::normalize(notification, origin);

    // Internet Identity refused this recipient recently: the send is counted
    // as paused and nothing else, until the pause ends and a send tests them
    // again.
    let is_paused = with_store(|store| {
        let is_paused = store.is_paused(recipient, now);
        if is_paused {
            let funnel = store.funnel_of(&notification);
            store.record(now, Event::Paused, 1);
            store.record_in_funnel(funnel, Event::Paused, 1);
        }
        is_paused
    })
    .unwrap_or(false);
    if is_paused {
        return;
    }

    // The app asked, so the hour and the funnel it asked in count the ask,
    // whether or not there is anything to send it through.
    let funnel = with_store(|store| {
        let funnel = store.funnel_of(&notification);
        store.record(now, Event::Queued, 1);
        store.record_in_funnel(funnel, Event::Queued, 1);
        for issue in issues {
            store.record_error(
                now,
                issue.kind,
                Occurrence {
                    field: Some(issue.field.to_string()),
                    value: issue.value,
                    recipient: Some(recipient),
                    key: key.clone(),
                    detail: issue.detail,
                },
            );
        }
        funnel
    })
    .unwrap_or_default();
    let dropped = |store: &mut Store| {
        store.record(now, Event::Dropped, 1);
        store.record_in_funnel(funnel, Event::Dropped, 1);
    };
    let refused = |store: &mut Store, kind: ErrorKind, detail: String| {
        dropped(store);
        store.record_error(
            now,
            kind,
            Occurrence {
                recipient: Some(recipient),
                key: key.clone(),
                detail,
                ..Occurrence::default()
            },
        );
    };

    if recipient == Principal::anonymous() {
        with_store(|store| {
            refused(
                store,
                ErrorKind::AnonymousRecipient,
                "the anonymous principal, nobody to send to".into(),
            )
        });
        report_errors();
        return;
    }

    let config = match config {
        Ok(config) => config,
        Err(why) => {
            note(why, now);
            with_store(dropped);
            report_errors();
            return;
        }
    };

    if sender(&config).is_none() {
        note(Misconfigured::Sender, now);
        with_store(dropped);
        report_errors();
        return;
    }

    let lifetime = u64::try_from(lifetime.as_nanos()).unwrap_or(u64::MAX);
    let delay = u64::try_from(delay.as_nanos()).unwrap_or(u64::MAX);
    let added = with_store(|store| {
        // A resend of one not yet with Internet Identity is due no later than
        // it was, since a delay never postpones what is already waiting, and
        // no earlier than a time Internet Identity's answer set.
        let pending = key.as_deref().map(|key| ids::keyed(recipient, key));
        let pending_due_at = pending.and_then(|id| store.pending_due_at(id));
        let ii_hold_until = pending.and_then(|id| store.ii_hold_until(id));
        // It goes out when its delay is up, or sooner where a resend keeps an
        // earlier time, and expires its lifetime after that. A hold from
        // Internet Identity moves when it goes, not when it expires.
        let goes_out_at = pending_due_at.map_or(now.saturating_add(delay), |pending_due_at| {
            pending_due_at.min(now.saturating_add(delay)).max(now)
        });
        let added = store.add(
            recipient,
            notification,
            goes_out_at.saturating_add(lifetime),
            config.capacity_bytes as u64,
            now,
        );
        if let Some(id) = added {
            let due_at = now.saturating_add(delay);
            match pending_due_at {
                Some(pending_due_at) => store.reschedule(
                    id,
                    pending_due_at.min(due_at).max(ii_hold_until.unwrap_or(0)),
                    now,
                ),
                None if delay > 0 => store.reschedule(id, due_at, now),
                None => {}
            }
        }
        if added.is_none() {
            refused(
                store,
                ErrorKind::OverCapacity,
                format!(
                    "does not fit {} bytes, even after eviction",
                    config.capacity_bytes
                ),
            );
        }
        added
    });

    // Refused by the ceiling, or `init` was never called: nothing to wake for.
    if let Some(Some(_)) = added {
        arm();
    }
    report_errors();
}

/// Sends through this canister, and trusts it on a pull, in place of the
/// `notification_sender` variable; `None` goes back to the variable. For a
/// test canister retargeting Internet Identity at runtime, and not remembered
/// across an upgrade.
pub fn set_sender(sender: Option<Principal>) {
    SENDER.set(sender);
}

/// Records that somebody acted on the notification a channel showed them.
pub fn notification_opened(id: NotificationId) {
    if !is_reader_of(id) {
        return;
    }
    with_store(|store| store.mark_opened(id, time()));
}

/// Drops a funnel's row. What it counted goes with it, and notifications still
/// carrying it are counted in their hour alone. `name` is cleaned as `send`
/// cleans [`Notification::funnel`], so the name the app sent finds its row.
pub fn forget_funnel(name: &str) {
    let Some(name) = input::funnel(name) else {
        return;
    };
    with_store(|store| store.forget_funnel(&name));
}

/// Sends to `recipient` are queued again at once. A refusal from Internet
/// Identity, no channel or no such recipient, pauses a recipient: sends to
/// them are counted as [`Counts::paused`] and not queued, for ten minutes at
/// first, doubling every four days they stay unreachable, up to a day. An
/// accepted notification ends the pause, and so does this, for an app that
/// knows the recipient is back, such as when they sign in. Does nothing for a
/// recipient who is not paused.
pub fn resume(recipient: Principal) {
    with_store(|store| store.resume(recipient));
}

/// This notification no longer needs anyone's attention. One Internet
/// Identity does not have yet is deleted, unless Internet Identity has an
/// earlier send under its key. One it has stays readable, marked
/// [`Content::dismissed`], until it expires, so a device woken for it leaves it
/// alone instead of showing a stand-in.
pub fn dismiss(recipient: Principal, key: &str) {
    with_store(|store| store.dismiss(recipient, key));
}

/// The delivery pipeline, hour by hour: counts, and the funnel names the app
/// chose. Review those names before exposing it publicly.
pub fn metrics() -> Metrics {
    with_store(|store| Metrics {
        hours: store.hours(),
        funnels: store.funnels(),
        backlog: store.backlog(),
        misconfigured: store.misconfigured(),
    })
    .unwrap_or(Metrics {
        hours: Vec::new(),
        funnels: Vec::new(),
        backlog: 0,
        misconfigured: None,
    })
}

/// The last 50 errors, newest first, with the value that caused each.
///
/// They hold user data: the values an app passed, such as the text of a chat
/// message given as a title, and who they were for. The library exposes
/// nothing by itself, so a method an app writes to expose them is for its
/// operators alone.
pub fn recent_errors() -> Vec<ErrorSeen> {
    with_store(|store| store.recent_errors()).unwrap_or_default()
}

/// Answers a content pull, by Internet Identity or by the recipient's own
/// service worker, for an app that would rather
/// declare the endpoint itself than use [`endpoints!`].
pub fn notification_content(id: NotificationId) -> Option<Content> {
    if !is_reader_of(id) {
        return None;
    }
    let mut content = with_store(|store| store.content_of(id, time())).flatten()?;
    // A path is joined to the frontend as it is configured now, so what is
    // queued follows a switch between frontends of one derivation origin.
    if let (Some(path), Ok(config)) = (content.url.as_deref(), configured()) {
        if path.starts_with('/') {
            content.url = Some(input::absolute(&config.origin, path));
        }
    }
    Some(content)
}

/// Records that a channel showed the notification.
pub fn notification_received(id: NotificationId) {
    if !is_reader_of(id) {
        return;
    }
    with_store(|store| store.holds(id) && store.mark_received(id, time()));
}

/// The endpoints a channel calls, Internet Identity or the recipient's own
/// service worker: a `query` for the content, and an `update` each for the
/// receipt and the click.
#[macro_export]
macro_rules! endpoints {
    () => {
        // The type is imported rather than named in the signature, and
        // `ic_cdk` is left unqualified, because `ic_cdk::export_candid!`
        // re-parses these signatures and chokes on a leading `::`, which is
        // exactly what `$crate` expands to.
        use $crate::types::Content as IiNotificationContent;

        #[ic_cdk::query]
        fn _internet_identity_notification_content(id: u64) -> Option<IiNotificationContent> {
            $crate::notification_content(id)
        }

        #[ic_cdk::update]
        fn _internet_identity_notification_received(id: u64) {
            $crate::notification_received(id)
        }

        #[ic_cdk::update]
        fn _internet_identity_notification_opened(id: u64) {
            $crate::notification_opened(id)
        }
    };
}

fn configured() -> Result<Config, Misconfigured> {
    config::read()
}

/// Who this canister sends through, and whose caller info it trusts: what
/// [`set_sender`] was given, or the configured variable.
fn sender(config: &Config) -> Option<Principal> {
    SENDER.with_borrow(|sender| *sender).or(config.sender)
}

/// Records what keeps notifications in the outbox: the current state, and one
/// more error of its kind for this attempt.
fn note(why: Misconfigured, now: u64) {
    let (kind, detail) = match why {
        Misconfigured::Origin => (
            ErrorKind::OriginUnset,
            "notification_origin is unset or empty",
        ),
        Misconfigured::Sender => (
            ErrorKind::SenderUnset,
            "notification_sender is unset or not a principal",
        ),
        Misconfigured::NotAuthorizedSender => (
            ErrorKind::NotAuthorizedSender,
            "the application does not list this canister as a sender",
        ),
        Misconfigured::NotListedFrontend => (
            ErrorKind::NotListedFrontend,
            "the derivation origin does not list notification_origin",
        ),
    };
    with_store(|store| {
        store.note(why, now);
        store.record_error(
            now,
            kind,
            Occurrence {
                detail: detail.into(),
                ..Occurrence::default()
            },
        );
    });
}

/// Hands the errors waiting for the app's handler over from a timer of the
/// library's own. Without a handler, nothing waits.
fn report_errors() {
    if ON_ERROR.get().is_none() {
        with_store(Store::take_reports);
        return;
    }
    if IS_REPORTING.get() || !with_store(|store| store.has_reports()).unwrap_or(false) {
        return;
    }
    IS_REPORTING.set(true);
    set_timer(Duration::ZERO, hand_over_reports());
}

/// Takes the waiting errors, and calls the handler with them from one more
/// timer: a trap in the handler then rolls back that timer alone, losing those
/// reports, rather than leaving them queued with nothing set to hand them
/// over.
async fn hand_over_reports() {
    IS_REPORTING.set(false);
    let Some(handler) = ON_ERROR.get() else {
        return;
    };
    let reports = with_store(Store::take_reports).unwrap_or_default();
    if reports.is_empty() {
        return;
    }
    set_timer(Duration::ZERO, async move {
        for report in &reports {
            handler(report);
        }
    });
}

/// Internet Identity pulling this notification for its account, or that
/// account calling as itself.
///
/// Every holder of a notification-pull delegation for this app has caller info
/// for their own account, so the account is what separates them: an id is
/// derived from the recipient and a key, so whoever knows both can name another
/// account's notification.
fn is_reader_of(id: NotificationId) -> bool {
    let Some(recipient) = with_store(|store| store.recipient_of(id)).flatten() else {
        return false;
    };
    let signed_account = sender_info().map(|info| info.account);
    internal::caller_info::may_read(recipient, msg_caller(), signed_account)
}

/// Internet Identity signed this call's caller info, and it names our own
/// application: the derivation origin where one is configured, since that is
/// the origin a pull delegation is minted for. Anything else is not ours to
/// answer.
fn sender_info() -> Option<SenderInfo> {
    let config = configured().ok()?;
    if Some(msg_caller_info_signer()?) != sender(&config) {
        return None;
    }

    let info = internal::caller_info::decode(&msg_caller_info_data())?;
    (info.origin == config.application_origin()).then_some(info)
}

/// Sets the wake-up for when the outbox next has something to do: the coalesce
/// window where anything is waiting, the due time where an entry is parked for
/// later or accepted content expires, and no timer at all for an empty outbox. A call in flight carries its
/// own wake-up, and one already set for later gives way to a nearer one.
fn arm() {
    arm_at(with_store(|store| store.next_due()).flatten());
}

/// Sets the wake-up for when accepted content next expires, and for nothing
/// waiting: what a flush does while the configuration is broken, since a wake-up
/// for a waiting entry would come back at once to the same answer. That expiry
/// is always ahead, because the flush has just swept everything up to now.
fn arm_for_expiry() {
    arm_at(with_store(|store| store.next_expiry()).flatten());
}

fn arm_at(due: Option<u64>) {
    if FLUSHING.with_borrow(|flushing| *flushing) {
        return;
    }
    let Some(due) = due else {
        return;
    };

    let now = time();
    let at = due.max(now + COALESCE.as_nanos() as u64);
    ARMED.with_borrow_mut(|armed| {
        if armed.is_some_and(|(_, when)| when <= at) {
            return;
        }
        if let Some((timer, _)) = armed.take() {
            clear_timer(timer);
        }
        *armed = Some((
            set_timer(Duration::from_nanos(at.saturating_sub(now)), flush_once()),
            at,
        ));
    });
}

async fn flush_once() {
    flush().await;
    report_errors();
}

async fn flush() {
    use Outcome::*;

    ARMED.set(None);
    if FLUSHING.with_borrow(|flushing| *flushing) {
        return;
    }

    // Expired content goes, and is counted, whatever the configuration. A
    // flush that stops at a misconfiguration wakes only for the next expiry.
    let now = time();
    with_store(|store| store.sweep(now));

    let config = match configured() {
        Ok(config) => config,
        Err(why) => {
            note(why, now);
            arm_for_expiry();
            return;
        }
    };

    let Some(sender) = sender(&config) else {
        note(Misconfigured::Sender, now);
        arm_for_expiry();
        return;
    };

    let batch = with_store(|store| {
        store.promote(now);
        let batch = store.take(store.batch_limit());
        let (live, _expired) = store.sendable(batch, now);
        live
    })
    .unwrap_or_default();

    if batch.is_empty() {
        // Nothing is sendable yet: a parked entry still has its turn coming.
        arm();
        return;
    }

    FLUSHING.set(true);
    let outcome = send_batch(sender, &config, &batch).await;
    FLUSHING.set(false);
    // The answer is counted in the hour it came back in.
    let now = time();

    match &outcome {
        TooMany(limit) => {
            with_store(|store| store.set_batch_limit((*limit).max(1)));
        }
        NotAuthorized => note(Misconfigured::NotAuthorizedSender, now),
        FrontendNotListed => note(Misconfigured::NotListedFrontend, now),
        Answered(not_accepted) => {
            if flush::has_accepted(&batch, not_accepted) {
                with_store(|store| store.clear_misconfigured());
            }
        }
        CallFailed(_) | InternalError(_) => {}
    }

    with_store(|store| flush::apply(store, batch, outcome, now));

    arm();
}

async fn send_batch(sender: Principal, config: &Config, batch: &[Entry]) -> Outcome {
    let arg = flush::arg(&config.origin, config.derivation_origin.as_deref(), batch);

    let response = Call::unbounded_wait(sender, "app_send_notification")
        .with_arg(&arg)
        .await;

    match response.map(|reply| reply.candid::<ii::SendNotificationResult>()) {
        Ok(Ok(result)) => flush::outcome_of(result),
        Ok(Err(error)) => Outcome::CallFailed(format!("the reply did not decode: {error}")),
        Err(error) => Outcome::CallFailed(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn principal(n: u64) -> Principal {
        Principal::from_slice(&n.to_be_bytes())
    }

    fn configured_as(sender: Option<Principal>) -> Config {
        Config {
            sender,
            origin: "https://app.example.com".to_string(),
            derivation_origin: None,
            capacity_bytes: 1_024,
        }
    }

    #[test]
    fn an_override_answers_for_the_variable_and_gives_it_back() {
        let from_variable = principal(1);
        let from_override = principal(2);
        let config = configured_as(Some(from_variable));

        assert_eq!(sender(&config), Some(from_variable));

        set_sender(Some(from_override));
        assert_eq!(sender(&config), Some(from_override));

        set_sender(None);
        assert_eq!(sender(&config), Some(from_variable));
    }

    #[test]
    fn an_override_is_enough_on_its_own() {
        let config = configured_as(None);
        assert_eq!(sender(&config), None, "nothing to send through");

        set_sender(Some(principal(3)));
        assert_eq!(sender(&config), Some(principal(3)));
        set_sender(None);
    }
}
