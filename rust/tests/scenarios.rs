//! A chat app and an Internet Identity, both fake, so scenarios can be run
//! without a replica. The library's canister layer is a batch, a call and
//! `flush::apply`; everything worth checking is on this side of the await.

use candid::Principal;
use ic_stable_structures::memory_manager::{MemoryId, MemoryManager};
use ic_stable_structures::DefaultMemoryImpl;
use identity_notifications::internal::flush::{self, Outcome};
use identity_notifications::internal::ii;
use identity_notifications::internal::store::{Entry, Event, Store};
use identity_notifications::{Memories, Notification, Urgency};
use std::collections::HashMap;
use std::time::Duration;

const HOUR: u64 = 3_600_000_000_000;
const MINUTE: u64 = 60_000_000_000;
/// Internet Identity's default, as the library mirrors it.
const RETENTION: u64 = 5 * MINUTE;
const MEMORY_IDS: Memories = Memories {
    entries: MemoryId::new(0),
    content: MemoryId::new(1),
    metrics: MemoryId::new(2),
    state: MemoryId::new(3),
    pauses: MemoryId::new(4),
};
const CAPACITY: u64 = 1_073_741_824;

/// Whether Internet Identity knows a recipient, and whether they have a
/// channel.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Known {
    Reachable,
    NoChannel,
}

struct World {
    store: Store,
    known: HashMap<Principal, Known>,
    room_per_flush: usize,
    batch_limit: usize,
}

struct Flushed {
    sent: usize,
    accepted: usize,
}

impl World {
    fn new(room_per_flush: usize) -> Self {
        // Off-canister, `DefaultMemoryImpl` is a plain vector, so the stable
        // maps run in a test without a replica.
        let manager = Box::leak(Box::new(MemoryManager::init(DefaultMemoryImpl::default())));
        Self {
            store: Store::new(manager, MEMORY_IDS, 0),
            known: HashMap::new(),
            room_per_flush,
            batch_limit: 1_000,
        }
    }

    fn reachable(&mut self, who: Principal) {
        self.known.insert(who, Known::Reachable);
    }

    fn no_channel(&mut self, who: Principal) {
        self.known.insert(who, Known::NoChannel);
    }

    fn send(&mut self, to: Principal, notification: Notification, now: u64) {
        let lifetime = notification
            .expires_in
            .map_or(RETENTION, |lifetime| lifetime.as_nanos() as u64);
        let delay = notification
            .delay
            .map_or(0, |delay| delay.as_nanos() as u64);
        if self.store.is_paused(to, now) {
            self.store.record(now, Event::Paused, 1);
            return;
        }
        self.store.record(now, Event::Queued, 1);
        let pending = notification
            .key
            .as_deref()
            .map(|key| identity_notifications::internal::ids::keyed(to, key));
        let pending_due_at = pending.and_then(|id| self.store.pending_due_at(id));
        let ii_hold_until = pending.and_then(|id| self.store.ii_hold_until(id));
        let goes_out_at = pending_due_at.map_or(now + delay, |pending_due_at| {
            pending_due_at.min(now + delay).max(now)
        });
        let added = self
            .store
            .add(to, notification, goes_out_at + lifetime, CAPACITY, now);
        if let Some(id) = added {
            match pending_due_at {
                Some(pending_due_at) => self.store.reschedule(
                    id,
                    pending_due_at
                        .min(now + delay)
                        .max(ii_hold_until.unwrap_or(0)),
                    now,
                ),
                None if delay > 0 => self.store.reschedule(id, now + delay, now),
                None => {}
            }
        }
    }

    /// One flush: what Internet Identity would answer, applied the way the
    /// canister layer applies it.
    fn flush(&mut self, now: u64) -> Flushed {
        self.store.sweep(now);
        self.store.promote(now);
        let batch = self.store.take(self.batch_limit);
        let (batch, _) = self.store.sendable(batch, now);
        if batch.is_empty() {
            return Flushed {
                sent: 0,
                accepted: 0,
            };
        }

        let mut not_accepted: Vec<ii::NotAccepted> = batch
            .iter()
            .filter_map(|entry| {
                let reason = match self.known.get(&entry.recipient) {
                    None => ii::NotAcceptedReason::NoSuchRecipient,
                    Some(Known::NoChannel) => ii::NotAcceptedReason::NoChannel,
                    Some(Known::Reachable) => return None,
                };
                Some(ii::NotAccepted {
                    id: entry.id,
                    recipient: entry.recipient,
                    reason,
                })
            })
            .collect();

        // Capacity: anything beyond the origin's room this flush is deferred.
        let taken = batch.len() - not_accepted.len();
        let deferrals = taken.saturating_sub(self.room_per_flush);
        for entry in batch.iter().rev().take(deferrals) {
            not_accepted.push(ii::NotAccepted {
                id: entry.id,
                recipient: entry.recipient,
                reason: ii::NotAcceptedReason::Deferred {
                    retry_after: now + MINUTE,
                },
            });
        }

        let flushed = Flushed {
            sent: batch.len(),
            accepted: batch.len() - not_accepted.len(),
        };
        flush::apply(&mut self.store, batch, Outcome::Answered(not_accepted), now);
        flushed
    }

    fn dropped(&self) -> u64 {
        self.store
            .hours()
            .iter()
            .map(|bucket| bucket.counts.dropped)
            .sum()
    }
}

fn user(n: u64) -> Principal {
    Principal::from_slice(&n.to_be_bytes())
}

fn message(key: &str, urgency: Option<Urgency>) -> Notification {
    Notification {
        title: "New message".into(),
        body: Some("hello".into()),
        key: Some(key.into()),
        urgency,
        ..Default::default()
    }
}

#[test]
fn a_small_group_of_active_people_is_one_batch() {
    let mut world = World::new(1_000);
    for i in 0..5 {
        world.reachable(user(i));
    }

    for i in 1..5 {
        world.send(user(i), message("chat-room", None), HOUR);
    }

    let flushed = world.flush(HOUR);
    assert_eq!((flushed.sent, flushed.accepted), (4, 4));
    assert_eq!(world.store.backlog(), 0);
}

#[test]
fn a_dormant_group_is_paused_after_one_refusal() {
    let mut world = World::new(10_000);
    for i in 0..50 {
        world.reachable(user(i));
    }

    for i in 0..1_000 {
        world.send(user(i), message("chat-big", None), HOUR);
    }
    let first = world.flush(HOUR);
    assert_eq!((first.sent, first.accepted), (1_000, 50));

    assert_eq!(
        world.store.backlog(),
        0,
        "the refused are dropped, not parked"
    );
    assert_eq!(world.dropped(), 950);

    // Second message, same conversation, within the pause: the 950 refused
    // are not queued, and counted as paused.
    let at = HOUR + MINUTE;
    for i in 0..1_000 {
        world.send(user(i), message("chat-big", None), at);
    }
    let second = world.flush(at);
    assert_eq!((second.sent, second.accepted), (50, 50));
    assert_eq!(counted(&world, |counts| counts.paused), 950);
    assert_eq!(counted(&world, |counts| counts.queued), 1_050);
}

/// One counter, summed over every hour.
fn counted(world: &World, counter: impl Fn(&identity_notifications::Counts) -> u64) -> u64 {
    world
        .store
        .hours()
        .iter()
        .map(|bucket| counter(&bucket.counts))
        .sum()
}

#[test]
fn a_send_to_a_paused_recipient_counts_paused_and_nothing_else() {
    let mut world = World::new(10);
    world.no_channel(user(0));
    world.send(user(0), message("m", None), HOUR);
    world.flush(HOUR);
    let before = world.store.hours();

    world.send(user(0), message("m", None), HOUR + 1);

    let after = world.store.hours();
    assert_eq!(world.store.backlog(), 0, "not queued");
    assert_eq!(
        after
            .iter()
            .map(|bucket| {
                let mut counts = bucket.counts.clone();
                counts.paused = 0;
                counts
            })
            .collect::<Vec<_>>(),
        before
            .iter()
            .map(|bucket| bucket.counts.clone())
            .collect::<Vec<_>>(),
        "no other counter moved"
    );
    assert_eq!(counted(&world, |counts| counts.paused), 1);
}

#[test]
fn a_send_after_the_pause_tests_the_recipient_and_a_refusal_grows_it() {
    use identity_notifications::internal::pauses::{FIRST_PAUSE_NS, PAUSE_DOUBLING_NS};

    let mut world = World::new(10);
    world.no_channel(user(0));
    world.send(user(0), message("m", None), HOUR);
    world.flush(HOUR);
    assert!(world.store.is_paused(user(0), HOUR + FIRST_PAUSE_NS - 1));

    let later = HOUR + PAUSE_DOUBLING_NS;
    world.send(user(0), message("m", None), later);
    let flushed = world.flush(later);
    assert_eq!(
        (flushed.sent, flushed.accepted),
        (1, 0),
        "sent, and refused"
    );
    assert_eq!(
        world.store.pause_of(user(0)).map(|pause| pause.ends_at),
        Some(later + 2 * FIRST_PAUSE_NS)
    );
}

#[test]
fn an_accepted_notification_ends_the_pause() {
    use identity_notifications::internal::pauses::FIRST_PAUSE_NS;

    let mut world = World::new(10);
    world.no_channel(user(0));
    world.send(user(0), message("m", None), HOUR);
    world.flush(HOUR);

    world.reachable(user(0));
    let later = HOUR + FIRST_PAUSE_NS;
    world.send(user(0), message("m", None), later);
    assert_eq!(world.flush(later).accepted, 1);

    assert_eq!(world.store.pause_of(user(0)), None);
    assert_eq!(world.store.num_pauses(), 0);
}

#[test]
fn resume_lets_the_next_send_through() {
    let mut world = World::new(10);
    world.no_channel(user(0));
    world.send(user(0), message("m", None), HOUR);
    world.flush(HOUR);

    world.store.resume(user(0));
    world.store.resume(user(0));
    world.reachable(user(0));
    world.send(user(0), message("m", None), HOUR + 1);

    assert_eq!(world.flush(HOUR + 1).accepted, 1);
}

#[test]
fn a_resend_does_not_move_a_notification_before_iis_retry_time() {
    let mut world = World::new(0);
    world.reachable(user(0));
    world.send(user(0), message("m", None), HOUR);
    assert_eq!(world.flush(HOUR).accepted, 0, "deferred a minute");

    world.send(user(0), message("m", None), HOUR + 1);

    assert_eq!(world.store.next_due(), Some(HOUR + MINUTE));
    assert_eq!(world.flush(HOUR + 1).sent, 0, "still held");
    world.room_per_flush = 10;
    assert_eq!(world.flush(HOUR + MINUTE).accepted, 1);
}

#[test]
fn a_resend_does_not_move_a_notification_before_the_misconfiguration_wait() {
    let mut world = World::new(10);
    world.reachable(user(0));
    world.send(user(0), message("m", None), HOUR);
    world.store.promote(HOUR);
    let batch = world.store.take(10);
    flush::apply(&mut world.store, batch, Outcome::NotAuthorized, HOUR);

    world.send(user(0), message("m", None), HOUR + 1);

    assert_eq!(
        world.store.next_due(),
        Some(HOUR + flush::MISCONFIGURED_RETRY_NS)
    );
    assert_eq!(world.flush(HOUR + 1).sent, 0, "still held");
}

/// Takes the batch out, as a flush does before its call.
fn take_batch(world: &mut World, now: u64) -> Vec<Entry> {
    world.store.promote(now);
    world.store.take(10)
}

fn answered(batch: &[Entry], reason: ii::NotAcceptedReason) -> Outcome {
    Outcome::Answered(
        batch
            .iter()
            .map(|entry| ii::NotAccepted {
                id: entry.id,
                recipient: entry.recipient,
                reason,
            })
            .collect(),
    )
}

#[test]
fn a_resend_while_its_batch_is_out_waits_for_the_retry_ii_asked_for() {
    let mut world = World::new(10);
    world.reachable(user(0));
    world.send(user(0), message("m", None), HOUR);
    let batch = take_batch(&mut world, HOUR);

    let mut resent = message("m", None);
    resent.body = Some("newer".into());
    world.send(user(0), resent, HOUR + 1);
    let retry_after = HOUR + MINUTE;
    let outcome = answered(&batch, ii::NotAcceptedReason::Deferred { retry_after });
    flush::apply(&mut world.store, batch, outcome, HOUR + 2);

    assert_eq!(world.store.backlog(), 1, "the replacement stands");
    assert_eq!(world.store.next_due(), Some(retry_after));
    assert_eq!(world.flush(HOUR + 3).sent, 0, "held");
    let id = identity_notifications::internal::ids::keyed(user(0), "m");
    assert_eq!(
        world
            .store
            .content_of(id, HOUR + 3)
            .and_then(|content| content.body),
        Some("newer".to_string()),
        "with its own content"
    );
    assert_eq!(world.flush(retry_after).accepted, 1);
}

#[test]
fn a_resend_while_its_batch_is_out_waits_out_the_misconfiguration() {
    let mut world = World::new(10);
    world.reachable(user(0));
    world.send(user(0), message("m", None), HOUR);
    let batch = take_batch(&mut world, HOUR);

    world.send(user(0), message("m", None), HOUR + 1);
    flush::apply(&mut world.store, batch, Outcome::NotAuthorized, HOUR + 2);

    assert_eq!(
        world.store.next_due(),
        Some(HOUR + 2 + flush::MISCONFIGURED_RETRY_NS)
    );
    assert_eq!(world.flush(HOUR + 3).sent, 0, "held");
}

#[test]
fn a_refusal_of_a_batch_a_resend_replaced_still_pauses_the_recipient() {
    let mut world = World::new(10);
    world.no_channel(user(0));
    world.send(user(0), message("m", None), HOUR);
    let batch = take_batch(&mut world, HOUR);

    world.send(user(0), message("m", None), HOUR + 1);
    let outcome = answered(&batch, ii::NotAcceptedReason::NoChannel);
    flush::apply(&mut world.store, batch, outcome, HOUR + 2);

    assert!(world.store.is_paused(user(0), HOUR + 2));
    assert_eq!(world.store.backlog(), 1, "the replacement is not dropped");
    assert_eq!(world.dropped(), 0);
}

#[test]
fn a_short_lived_resend_does_not_lose_iis_retry_time_for_a_later_one() {
    let mut world = World::new(10);
    world.reachable(user(0));
    let lasting = |minutes: u64| Notification {
        expires_in: Some(Duration::from_secs(minutes * 60)),
        ..message("m", None)
    };
    world.send(user(0), lasting(60), HOUR);
    let batch = take_batch(&mut world, HOUR);
    let retry_after = HOUR + 20 * MINUTE;
    let outcome = answered(&batch, ii::NotAcceptedReason::Deferred { retry_after });
    flush::apply(&mut world.store, batch, outcome, HOUR);

    world.send(user(0), lasting(10), HOUR + 1);
    world.send(user(0), lasting(60), HOUR + 2);

    assert_eq!(world.store.next_due(), Some(retry_after));
    assert_eq!(world.flush(retry_after - 1).sent, 0, "held");
    assert_eq!(world.flush(retry_after).accepted, 1);
}

#[test]
fn the_expiry_counts_from_when_a_held_notification_goes_out() {
    let mut world = World::new(10);
    world.reachable(user(0));
    let held_with = |delay_minutes: u64, expiry_minutes: u64| Notification {
        delay: Some(Duration::from_secs(delay_minutes * 60)),
        expires_in: Some(Duration::from_secs(expiry_minutes * 60)),
        ..message("m", None)
    };

    world.send(user(0), held_with(30, 5), HOUR);
    world.send(user(0), held_with(30, 60), HOUR + MINUTE);

    assert_eq!(world.store.next_due(), Some(HOUR + 30 * MINUTE));
    assert_eq!(world.flush(HOUR + 30 * MINUTE - 1).sent, 0, "still held");
    let batch = take_batch(&mut world, HOUR + 30 * MINUTE);
    assert_eq!(batch.len(), 1);
    assert_eq!(
        batch[0].expires_at,
        HOUR + 90 * MINUTE,
        "60 minutes from minute 30"
    );
}

#[test]
fn a_resend_that_goes_sooner_expires_from_then() {
    let mut world = World::new(10);
    world.reachable(user(0));
    let held_with = |delay_minutes: u64, expiry_minutes: u64| Notification {
        delay: Some(Duration::from_secs(delay_minutes * 60)),
        expires_in: Some(Duration::from_secs(expiry_minutes * 60)),
        ..message("m", None)
    };

    world.send(user(0), held_with(30, 60), HOUR);
    world.send(user(0), held_with(5, 10), HOUR + MINUTE);

    assert_eq!(world.store.next_due(), Some(HOUR + 6 * MINUTE));
    let batch = take_batch(&mut world, HOUR + 6 * MINUTE);
    assert_eq!(batch.len(), 1);
    assert_eq!(
        batch[0].expires_at,
        HOUR + 16 * MINUTE,
        "10 minutes from minute 6"
    );
}

/// Refused once, then sent again once the pause is over and out with a batch
/// when the app does or does not resume the recipient, before Internet
/// Identity's refusal is applied. Answers whether they are paused after.
fn refused_again_after(resume: bool) -> (World, bool) {
    use identity_notifications::internal::pauses::FIRST_PAUSE_NS;

    let mut world = World::new(10);
    world.no_channel(user(0));
    world.send(user(0), message("m", None), HOUR);
    world.flush(HOUR);

    let later = HOUR + FIRST_PAUSE_NS;
    world.send(user(0), message("m", None), later);
    let batch = take_batch(&mut world, later);
    if resume {
        world.store.resume(user(0));
    }
    let outcome = answered(&batch, ii::NotAcceptedReason::NoChannel);
    flush::apply(&mut world.store, batch, outcome, later + 1);

    let is_paused = world.store.is_paused(user(0), later + 2);
    (world, is_paused)
}

#[test]
fn a_resume_while_the_batch_is_out_outlasts_its_refusal() {
    let (mut world, is_paused) = refused_again_after(true);
    assert!(!is_paused);

    world.send(user(0), message("m", None), HOUR + 20 * MINUTE);
    assert_eq!(world.store.backlog(), 1, "queued");
    assert_eq!(world.dropped(), 2, "both refused notifications dropped");
}

#[test]
fn a_refusal_without_a_resume_pauses_again() {
    let (mut world, is_paused) = refused_again_after(false);
    assert!(is_paused);

    world.send(user(0), message("m", None), HOUR + 20 * MINUTE);
    assert_eq!(world.store.backlog(), 0, "not queued");
}

#[test]
fn a_resend_expiring_before_iis_retry_time_expires_unsent_then() {
    let mut world = World::new(10);
    world.reachable(user(0));
    let lasting = Notification {
        expires_in: Some(Duration::from_secs(60 * 60)),
        ..message("m", None)
    };
    world.send(user(0), lasting, HOUR);
    let batch = take_batch(&mut world, HOUR);
    let retry_after = HOUR + 30 * MINUTE;
    let outcome = answered(&batch, ii::NotAcceptedReason::Deferred { retry_after });
    flush::apply(&mut world.store, batch, outcome, HOUR);

    let short = Notification {
        expires_in: Some(Duration::from_secs(5 * 60)),
        ..message("m", None)
    };
    world.send(user(0), short, HOUR + 1);
    let expiry = HOUR + 1 + 5 * MINUTE;

    assert_eq!(world.store.next_due(), Some(expiry));
    assert_eq!(world.flush(expiry).sent, 0, "expired, not sent");
    assert_eq!(world.dropped(), 1);
    let id = identity_notifications::internal::ids::keyed(user(0), "m");
    assert_eq!(world.store.content_of(id, expiry), None, "its content gone");
    assert_eq!(world.store.backlog(), 0);
}

#[test]
fn a_resend_still_shortens_a_retry_after_a_failed_call() {
    let mut world = World::new(10);
    world.reachable(user(0));
    world.send(user(0), message("m", None), HOUR);
    world.store.promote(HOUR);
    let batch = world.store.take(10);
    flush::apply(
        &mut world.store,
        batch,
        Outcome::CallFailed("unreachable".into()),
        HOUR,
    );

    world.send(user(0), message("m", None), HOUR + 1);

    assert_eq!(world.flush(HOUR + 1).accepted, 1);
}

#[test]
fn a_campaign_and_the_chat_share_every_batch() {
    let mut world = World::new(10_000);
    for i in 0..200 {
        world.reachable(user(i));
    }

    for i in 0..100 {
        world.send(
            user(i),
            message(&format!("campaign-{i}"), Some(Urgency::VeryLow)),
            HOUR,
        );
    }
    for i in 100..200 {
        world.send(
            user(i),
            message(&format!("chat-{i}"), Some(Urgency::High)),
            HOUR,
        );
    }

    world.store.promote(HOUR);
    let batch = world.store.take(15);
    let urgent = batch.iter().filter(|entry| entry.lane == 0).count();

    // Weights are 8 : 4 : 2 : 1, so a fifteen-entry batch is mostly urgent —
    // and the campaign still moves.
    assert_eq!((urgent, batch.len() - urgent), (14, 1));
}

#[test]
fn deferral_is_not_refusal() {
    let mut world = World::new(2);
    for i in 0..5 {
        world.reachable(user(i));
    }
    for i in 0..5 {
        world.send(user(i), message(&format!("m-{i}"), None), HOUR);
    }

    assert_eq!(world.flush(HOUR).accepted, 2);
    assert_eq!(world.store.backlog(), 3);
    assert_eq!(world.flush(HOUR + 60).sent, 0, "not due yet");

    world.room_per_flush = 10;
    let second = world.flush(HOUR + MINUTE);
    assert_eq!((second.sent, second.accepted), (3, 3));
    assert_eq!(world.store.backlog(), 0);
}

#[test]
fn a_refusal_drops_the_notification_and_its_content() {
    let mut world = World::new(10);
    world.no_channel(user(0));

    let mut notification = message("m", None);
    notification.expires_in = Some(Duration::from_nanos(HOUR));
    world.send(user(0), notification, HOUR);

    assert_eq!(world.flush(HOUR).accepted, 0);
    assert_eq!(world.store.backlog(), 0);
    assert_eq!(world.dropped(), 1);
    let id = identity_notifications::internal::ids::keyed(user(0), "m");
    assert_eq!(world.store.content_of(id, HOUR), None);
}

fn held(key: &str) -> Notification {
    Notification {
        delay: Some(Duration::from_secs(30)),
        ..message(key, None)
    }
}

#[test]
fn a_delayed_notification_goes_out_when_its_delay_is_up() {
    let mut world = World::new(10);
    world.reachable(user(0));
    let delay = 30_000_000_000;

    world.send(user(0), held("chat-room"), HOUR);

    assert_eq!(world.store.next_due(), Some(HOUR + delay));
    assert_eq!(world.flush(HOUR).sent, 0, "held");
    assert_eq!(world.flush(HOUR + delay - 1).sent, 0, "still held");
    let flushed = world.flush(HOUR + delay);
    assert_eq!((flushed.sent, flushed.accepted), (1, 1));
}

#[test]
fn a_held_notification_is_deleted_by_dismiss() {
    let mut world = World::new(10);
    world.reachable(user(0));

    world.send(user(0), held("chat-room"), HOUR);
    let id = identity_notifications::internal::ids::keyed(user(0), "chat-room");
    assert!(world.store.content_of(id, HOUR).is_some());

    world.store.dismiss(user(0), "chat-room");

    assert_eq!(world.store.content_of(id, HOUR), None);
    assert_eq!(world.store.backlog(), 0);
    assert_eq!(world.store.next_due(), None);
    assert_eq!(world.flush(HOUR + MINUTE).sent, 0);
    assert_eq!(world.dropped(), 0);
}

fn held_for(key: &str, seconds: u64) -> Notification {
    Notification {
        delay: Some(Duration::from_secs(seconds)),
        ..message(key, None)
    }
}

#[test]
fn a_resend_without_a_delay_sends_a_held_one_now() {
    let mut world = World::new(10);
    world.reachable(user(0));

    world.send(user(0), held("chat-room"), HOUR);
    world.send(user(0), message("chat-room", None), HOUR + 1);

    let flushed = world.flush(HOUR + 1);
    assert_eq!((flushed.sent, flushed.accepted), (1, 1));
    let id = identity_notifications::internal::ids::keyed(user(0), "chat-room");
    assert_eq!(
        world
            .store
            .content_of(id, HOUR + 1)
            .map(|content| content.body),
        Some(Some("hello".to_string()))
    );
}

#[test]
fn a_resend_with_a_shorter_delay_sends_a_held_one_sooner() {
    let mut world = World::new(10);
    world.reachable(user(0));
    let second = 1_000_000_000;

    world.send(user(0), held_for("chat-room", 30), HOUR);
    world.send(user(0), held_for("chat-room", 5), HOUR + second);

    assert_eq!(world.store.next_due(), Some(HOUR + 6 * second));
    assert_eq!(world.flush(HOUR + 6 * second - 1).sent, 0, "still held");
    let flushed = world.flush(HOUR + 6 * second);
    assert_eq!((flushed.sent, flushed.accepted), (1, 1));
}

#[test]
fn a_resend_with_a_longer_delay_does_not_postpone_a_held_one() {
    let mut world = World::new(10);
    world.reachable(user(0));
    let second = 1_000_000_000;

    world.send(user(0), held_for("chat-room", 30), HOUR);
    world.send(user(0), held_for("chat-room", 30), HOUR + 20 * second);

    assert_eq!(world.store.next_due(), Some(HOUR + 30 * second));
    let flushed = world.flush(HOUR + 30 * second);
    assert_eq!((flushed.sent, flushed.accepted), (1, 1));
}

#[test]
fn accepted_content_is_kept_until_it_expires_and_no_longer() {
    let mut world = World::new(10);
    world.reachable(user(0));
    world.send(user(0), message("kept", None), HOUR);
    world.flush(HOUR);

    let id = identity_notifications::internal::ids::keyed(user(0), "kept");
    assert_eq!(
        world.store.content_of(id, 0).map(|content| content.title),
        Some("New message".to_string()),
        "a channel may still pull it"
    );

    world.flush(HOUR + RETENTION);
    assert!(
        world.store.content_of(id, 0).is_none(),
        "past its expiry nothing will pull it"
    );
}

/// What the three endpoints Internet Identity calls check the signed account
/// against: without it, any holder of a notification-pull delegation for this
/// app reads every other account's content.
#[test]
fn an_accepted_notification_says_which_account_may_pull_it() {
    let mut world = World::new(10);
    world.reachable(user(0));
    world.reachable(user(1));
    world.send(user(0), message("kept", None), HOUR);
    world.send(user(1), message("kept", None), HOUR);
    world.flush(HOUR);

    let theirs = identity_notifications::internal::ids::keyed(user(0), "kept");
    let others = identity_notifications::internal::ids::keyed(user(1), "kept");

    assert_eq!(world.store.recipient_of(theirs), Some(user(0)));
    assert_eq!(world.store.recipient_of(others), Some(user(1)));
    assert_ne!(
        theirs, others,
        "one key, two accounts, two notifications to keep apart"
    );

    world.flush(HOUR + RETENTION);
    assert!(
        world.store.content_of(theirs, 0).is_none(),
        "content goes at expiry"
    );
    assert!(
        world.store.recipient_of(theirs).is_none(),
        "and the recipient with it, so no pull is left unanswerable"
    );
}

/// An already accepted notification resent under the same key goes back out in
/// a batch, and the call to Internet Identity is awaited. A channel pulling in
/// that window is asking about content the app still holds, so it has to be
/// answered.
#[test]
fn a_notification_out_with_a_batch_still_says_who_it_is_for() {
    let mut world = World::new(10);
    world.reachable(user(0));
    world.send(user(0), message("kept", None), HOUR);
    world.flush(HOUR);

    let id = identity_notifications::internal::ids::keyed(user(0), "kept");
    world.send(user(0), message("kept", None), HOUR);

    let batch = world.store.take(world.batch_limit);
    assert_eq!(
        batch.len(),
        1,
        "the resent notification is out with a batch"
    );
    assert!(
        world.store.content_of(id, 0).is_some(),
        "and its content is still there to pull"
    );
    assert_eq!(
        world.store.recipient_of(id),
        Some(user(0)),
        "so the pull is answered rather than dropped as nothing"
    );

    flush::apply(&mut world.store, batch, Outcome::Answered(Vec::new()), HOUR);
    assert_eq!(world.store.recipient_of(id), Some(user(0)));
}

#[test]
fn a_campaign_nobody_opens_does_not_accumulate() {
    let mut world = World::new(10_000);
    for i in 0..500 {
        world.reachable(user(i));
    }

    for round in 0..4u64 {
        let at = HOUR + round * 2 * RETENTION;
        for i in 0..500 {
            world.send(
                user(i),
                message(&format!("campaign-{round}-{i}"), Some(Urgency::VeryLow)),
                at,
            );
        }
        assert_eq!(world.flush(at).accepted, 500);
    }

    // Every round's content is an expiry behind the next one, so what the
    // canister holds is one round's worth rather than four.
    let stale = identity_notifications::internal::ids::keyed(user(0), "campaign-0-0");
    let current = identity_notifications::internal::ids::keyed(user(0), "campaign-3-0");
    assert!(world.store.content_of(stale, 0).is_none());
    assert!(world.store.content_of(current, 0).is_some());
}

#[test]
fn a_batch_refused_as_too_large_is_not_lost() {
    let mut world = World::new(10_000);
    for i in 0..10 {
        world.reachable(user(i));
        world.send(user(i), message(&format!("m-{i}"), None), HOUR);
    }

    world.store.promote(HOUR);
    let batch = world.store.take(10);
    flush::apply(&mut world.store, batch, Outcome::TooMany(4), HOUR);
    assert_eq!(world.store.backlog(), 10);

    world.batch_limit = 4;
    let first = world.flush(HOUR);
    assert_eq!((first.sent, first.accepted), (4, 4));
    assert_eq!(world.store.backlog(), 6);
}

#[test]
fn a_batch_refused_for_an_unlisted_frontend_is_not_lost() {
    let mut world = World::new(10);
    for i in 0..3 {
        world.reachable(user(i));
        world.send(user(i), message(&format!("m-{i}"), None), HOUR);
    }

    world.store.promote(HOUR);
    let batch = world.store.take(10);
    let outcome = flush::outcome_of(Err(ii::SendNotificationError::NoSuchFrontend));
    assert!(matches!(outcome, Outcome::FrontendNotListed));
    flush::apply(&mut world.store, batch, outcome, HOUR);

    assert_eq!(world.store.backlog(), 3);
    assert_eq!(world.dropped(), 0);
    assert_eq!(
        world.flush(HOUR + 2_000_000_000).sent,
        0,
        "not again at the next coalesce window"
    );
    let flushed = world.flush(HOUR + flush::MISCONFIGURED_RETRY_NS);
    assert_eq!((flushed.sent, flushed.accepted), (3, 3));
}

#[test]
fn a_batch_refused_for_an_unlisted_sender_waits_without_spending_its_retry() {
    let mut world = World::new(10);
    world.reachable(user(0));
    world.send(user(0), message("m", None), HOUR);

    world.store.promote(HOUR);
    let batch = world.store.take(10);
    flush::apply(&mut world.store, batch, Outcome::NotAuthorized, HOUR);
    assert_eq!(world.store.backlog(), 1);
    assert_eq!(world.flush(HOUR + 2_000_000_000).sent, 0);

    world.store.promote(HOUR + flush::MISCONFIGURED_RETRY_NS);
    let batch = world.store.take(10);
    flush::apply(
        &mut world.store,
        batch,
        Outcome::NotAuthorized,
        HOUR + flush::MISCONFIGURED_RETRY_NS,
    );
    assert_eq!(world.store.backlog(), 1, "a second refusal drops nothing");
    assert_eq!(world.dropped(), 0);
}

#[test]
fn only_an_accepted_notification_confirms_the_configuration() {
    let mut world = World::new(10);
    world.send(user(0), message("a", None), HOUR);
    world.send(user(1), message("b", None), HOUR);
    world.store.promote(HOUR);
    let batch = world.store.take(10);
    let deferred = |entry: &Entry| ii::NotAccepted {
        id: entry.id,
        recipient: entry.recipient,
        reason: ii::NotAcceptedReason::Deferred {
            retry_after: HOUR + MINUTE,
        },
    };

    let every_entry_deferred: Vec<ii::NotAccepted> = batch.iter().map(deferred).collect();
    assert!(!flush::has_accepted(&batch, &every_entry_deferred));

    let one_accepted: Vec<ii::NotAccepted> = batch[1..].iter().map(deferred).collect();
    assert!(flush::has_accepted(&batch, &one_accepted));
}

#[test]
fn an_unlisted_sender_and_an_unlisted_frontend_are_told_apart() {
    let sender = flush::outcome_of(Err(ii::SendNotificationError::NoSuchSender));
    let frontend = flush::outcome_of(Err(ii::SendNotificationError::NoSuchFrontend));

    assert!(matches!(sender, Outcome::NotAuthorized));
    assert!(matches!(frontend, Outcome::FrontendNotListed));
}

#[test]
fn a_send_names_the_derivation_origin_only_where_one_is_configured() {
    let mut world = World::new(10);
    world.send(user(0), message("m", None), HOUR);
    world.store.promote(HOUR);
    let batch = world.store.take(10);

    let own = flush::arg("https://app.example.com", None, &batch);
    assert_eq!(own.origin, "https://app.example.com");
    assert_eq!(own.derivation_origin, None);

    let suite = flush::arg(
        "https://mail.suite.example",
        Some("https://suite.example"),
        &batch,
    );
    assert_eq!(suite.origin, "https://mail.suite.example");
    assert_eq!(
        suite.derivation_origin.as_deref(),
        Some("https://suite.example")
    );
    assert_eq!(suite.notifications.len(), 1);
}

#[test]
fn a_call_that_never_lands_keeps_the_notification() {
    let mut world = World::new(10);
    world.reachable(user(0));

    let mut notification = message("m", None);
    notification.expires_in = Some(Duration::from_nanos(2 * HOUR));
    world.send(user(0), notification, HOUR);

    world.store.promote(HOUR);
    let batch = world.store.take(10);
    flush::apply(
        &mut world.store,
        batch,
        Outcome::CallFailed("unreachable".into()),
        HOUR,
    );

    assert_eq!(world.store.backlog(), 1);
    assert_eq!(world.flush(HOUR + 60).sent, 0);
    assert_eq!(world.flush(3 * HOUR - 1).accepted, 1);
}

#[test]
fn an_upgrade_serialises_nothing_and_loses_nothing() {
    let manager = Box::leak(Box::new(MemoryManager::init(DefaultMemoryImpl::default())));
    let id = identity_notifications::internal::ids::keyed(user(0), "pending");

    {
        let mut store = Store::new(manager, MEMORY_IDS, 0);
        store.add(
            user(0),
            message("pending", None),
            HOUR + RETENTION,
            CAPACITY,
            HOUR,
        );
        store.record(HOUR, Event::Queued, 1);
    }

    // The same memories, a fresh handle: what a post_upgrade does.
    let reopened = Store::new(manager, MEMORY_IDS, 0);
    assert!(reopened.content_of(id, 0).is_some(), "content survives");
    assert_eq!(reopened.backlog(), 1, "the outbox survives");
    assert_eq!(reopened.hours().len(), 1, "metrics survive");
}

fn in_funnel(key: &str, funnel: &str) -> Notification {
    Notification {
        funnel: Some(funnel.into()),
        expires_in: Some(Duration::from_nanos(2 * HOUR)),
        ..message(key, None)
    }
}

#[test]
fn a_receipt_counts_in_the_hour_and_funnel_the_notification_came_in() {
    let mut world = World::new(10);
    world.reachable(user(0));
    let id = world
        .store
        .add(user(0), in_funnel("m", "launch"), 3 * HOUR, CAPACITY, HOUR)
        .expect("added");
    assert_eq!(world.flush(HOUR).accepted, 1);

    assert!(world.store.mark_received(id, 0));
    assert!(
        !world.store.mark_received(id, 0),
        "a second channel adds nothing"
    );

    let hours = world.store.hours();
    assert_eq!(hours.len(), 1, "no bucket for the hour of the receipt");
    assert_eq!((hours[0].start, hours[0].counts.received), (HOUR, 1));
    assert_eq!(world.store.funnels()[0].counts.received, 1);
}

/// A channel can show a notification and report it while the batch carrying it
/// is still being sent, such as the earlier push of a key that is being resent.
/// The receipt and the open count then, once, and the batch's outcome keeps
/// them, so the notification is not a drop when it expires.
#[test]
fn a_receipt_and_an_open_while_the_batch_is_out_are_kept() {
    let mut world = World::new(10);
    world.reachable(user(0));
    world.send(user(0), in_funnel("m", "launch"), HOUR);
    let id = identity_notifications::internal::ids::keyed(user(0), "m");

    world.store.promote(HOUR);
    let batch = world.store.take(10);
    assert_eq!(batch.len(), 1);

    assert!(world.store.mark_received(id, 0), "received mid-batch");
    assert!(world.store.mark_opened(id, 0), "and opened");
    flush::apply(&mut world.store, batch, Outcome::Answered(Vec::new()), HOUR);

    assert!(!world.store.mark_received(id, 0), "counted once");
    assert!(!world.store.mark_opened(id, 0), "counted once");

    world.flush(3 * HOUR);
    let counts = world.store.hours()[0].counts.clone();
    assert_eq!((counts.received, counts.opened, counts.dropped), (1, 1, 0));
    assert_eq!(world.store.funnels()[0].counts.received, 1);
}

#[test]
fn a_call_that_never_lands_twice_drops_in_the_hour_and_funnel_it_came_in() {
    let mut world = World::new(10);
    world.send(user(0), in_funnel("m", "launch"), HOUR);

    for now in [HOUR, 3 * HOUR - 1] {
        world.store.promote(now);
        let batch = world.store.take(10);
        assert_eq!(batch.len(), 1);
        flush::apply(
            &mut world.store,
            batch,
            Outcome::CallFailed("unreachable".into()),
            now,
        );
    }

    let hours = world.store.hours();
    assert_eq!((hours[0].start, hours[0].counts.dropped), (HOUR, 1));
    assert!(
        hours[1..].iter().all(|hour| hour.counts.dropped == 0),
        "nothing counted in the hour of the drop, only its call's error"
    );
    assert_eq!(world.store.funnels()[0].counts.dropped, 1);
}

fn errors_of(world: &World, kind: identity_notifications::ErrorKind) -> u64 {
    world
        .store
        .hours()
        .iter()
        .flat_map(|bucket| bucket.errors.iter())
        .filter(|(seen, _)| *seen == kind)
        .map(|(_, count)| count)
        .sum()
}

#[test]
fn every_refusal_and_failed_call_is_an_error_and_a_deferral_is_not() {
    use identity_notifications::ErrorKind;

    let mut world = World::new(10);
    world.no_channel(user(0));
    world.send(user(0), message("a", None), HOUR);
    world.send(user(1), message("b", None), HOUR);

    world.flush(HOUR);
    assert_eq!(errors_of(&world, ErrorKind::NoChannel), 1);
    assert_eq!(errors_of(&world, ErrorKind::NoSuchRecipient), 1);
    assert!(world
        .store
        .recent_errors()
        .iter()
        .any(|seen| seen.kind == ErrorKind::NoChannel && seen.recipient == Some(user(0))));

    world.store.promote(2 * HOUR);
    let batch = world.store.take(10);
    flush::apply(
        &mut world.store,
        batch,
        Outcome::CallFailed("reject code 2: unreachable".into()),
        2 * HOUR,
    );
    assert_eq!(errors_of(&world, ErrorKind::CallFailed), 1, "once per call");
    let call = world
        .store
        .recent_errors()
        .into_iter()
        .find(|seen| seen.kind == ErrorKind::CallFailed)
        .unwrap();
    assert_eq!(call.detail, "reject code 2: unreachable");

    let mut world = World::new(0);
    world.reachable(user(2));
    world.reachable(user(3));
    world.send(user(2), message("c", None), HOUR);
    world.send(user(3), message("d", None), HOUR);
    world.flush(HOUR);
    let deferred: u64 = world.store.hours().iter().map(|b| b.counts.deferred).sum();
    assert_eq!(deferred, 2);
    assert!(
        world.store.recent_errors().is_empty(),
        "a deferral is no error"
    );

    world.store.promote(HOUR + MINUTE);
    let batch = world.store.take(10);
    flush::apply(&mut world.store, batch, Outcome::TooMany(1), HOUR + MINUTE);
    assert_eq!(errors_of(&world, ErrorKind::BatchTooLarge), 1);
}
