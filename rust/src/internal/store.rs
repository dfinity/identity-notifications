//! Everything the library holds, in stable memory.
//!
//! Every stored value is CBOR, through minicbor, with each field under a fixed
//! index. The state cell says which storage format the maps were written in:
//! one that holds no format belongs to a fresh install, or to a canister that
//! kept the maps in a format before this one, and the maps are started empty
//! rather than read.

use super::codec;
use super::ids;
use super::keys::{self, EntryKey};
use super::pauses::{Pauses, MAX_PAUSES};
use crate::types::{
    Bucket, Content, ErrorKind, ErrorSeen, Funnel, Misconfigured, MisconfiguredSince, Notification,
    NotificationId, Value,
};
use candid::Principal;
use ic_stable_structures::memory_manager::{MemoryId, MemoryManager, VirtualMemory};
use ic_stable_structures::storable::{Bound, Storable};
use ic_stable_structures::{BTreeMap, DefaultMemoryImpl, StableCell};
use minicbor::{Decode, Encode};
use std::borrow::Cow;
use std::collections::{BTreeSet, VecDeque};

pub type Memory = VirtualMemory<DefaultMemoryImpl>;

/// The stable memories the library keeps its state in. Content has its own
/// because a `StableBTreeMap` pages from its value bound, and content is
/// unbounded where a row is small and bounded.
#[derive(Clone, Copy, Debug)]
pub struct Memories {
    /// Notifications waiting to be sent, and where each one stands.
    pub entries: MemoryId,
    /// What a channel may still pull.
    pub content: MemoryId,
    /// An hour of the delivery pipeline per row, thirty days deep, and a row
    /// per funnel.
    pub metrics: MemoryId,
    /// The storage format the others are in, and the counters the library
    /// keeps across upgrades.
    pub state: MemoryId,
    /// The recipients Internet Identity refused, each paused for a while.
    pub pauses: MemoryId,
}

/// The format the maps are written in. A state cell holding no format, `0`,
/// belongs to maps this version does not read.
pub const STORAGE_FORMAT_VERSION: u32 = 1;

/// What Internet Identity accepts in one call, until `TooManyNotifications`
/// says otherwise.
pub const BATCH_GUESS: usize = 1_000;

pub const WEIGHTS: [usize; 4] = [8, 4, 2, 1];
const LANES: u8 = 4;

const HOUR: u64 = 3_600_000_000_000;
const KEEP_HOURS: usize = 720;

/// How many errors `recent_errors` keeps.
const KEEP_ERRORS: usize = 50;

/// How many errors wait for the app's handler. Past that, new ones are not
/// reported, and are still counted and kept.
const KEEP_REPORTS: usize = 100;

/// How much of a value, key or detail an error keeps.
const ERROR_TEXT_LIMIT: usize = 256;

/// The counters the library keeps across upgrades, in the state cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct OutboxState {
    /// [`STORAGE_FORMAT_VERSION`] once the maps are in it, `0` before.
    #[n(0)]
    pub storage_format_version: u32,
    /// What the content map holds, as the capacity ceiling counts it.
    #[n(1)]
    pub stored_content_bytes: u64,
    /// Notifications Internet Identity has not accepted yet: waiting, parked
    /// or out with a batch.
    #[n(2)]
    pub num_notifications_awaiting_acceptance: u64,
}

/// Unbounded, since the cell is one value and pages nothing.
impl Storable for OutboxState {
    const BOUND: Bound = Bound::Unbounded;

    fn to_bytes(&self) -> Cow<'_, [u8]> {
        Cow::Owned(encode(self))
    }

    fn into_bytes(self) -> Vec<u8> {
        encode(&self)
    }

    fn from_bytes(bytes: Cow<[u8]>) -> Self {
        decode(&bytes)
    }
}

fn encode<T: Encode<()>>(value: &T) -> Vec<u8> {
    minicbor::to_vec(value).expect("encoding into a vector does not fail")
}

fn decode<'bytes, T: Decode<'bytes, ()>>(bytes: &'bytes [u8]) -> T {
    minicbor::decode(bytes).expect("a value this storage format wrote decodes")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Entry {
    #[n(0)]
    pub id: NotificationId,
    #[cbor(n(1), with = "codec::principal")]
    pub recipient: Principal,
    #[n(2)]
    pub lane: u8,
    #[n(3)]
    pub expires_at: u64,
    #[n(4)]
    pub due_at: u64,
    /// Its one second attempt has been spent.
    #[n(5)]
    pub retried: bool,
    /// A channel has told the app it showed this one, so a second channel
    /// showing it too is not a second delivery to count.
    #[n(6)]
    pub received: bool,
    /// The hour this notification was queued in, which is the hour every step
    /// it takes afterwards is counted in: a bucket is one cohort, not one
    /// hour's worth of unrelated events.
    #[n(7)]
    pub queued_hour: u32,
    /// The funnel its app named, or none.
    #[n(8)]
    pub funnel: u16,
    /// Somebody acted on the notification a channel showed, which is the last
    /// thing that happens to one and the only stage the app can be sure of.
    #[n(9)]
    pub opened: bool,
    /// What its content costs toward the capacity ceiling, so planning room
    /// never reads content back.
    #[n(10)]
    pub size: u64,
    /// The app dismissed it while Internet Identity had it or was being given
    /// it. A device woken for it leaves it alone, and an answer that does not
    /// accept it deletes it.
    #[n(11)]
    pub dismissed: bool,
    /// Internet Identity has, or is being given, an earlier send under this
    /// key, so a device woken for that one may still pull this content.
    #[n(12)]
    pub has_earlier_delivery: bool,
    /// The time Internet Identity's answer said to wait for, zero for none:
    /// a retry it asked for, or the wait after it refused the application's
    /// configuration. Neither a resend nor its expiry moves the notification
    /// before it.
    #[n(13)]
    pub ii_hold_until: u64,
}

/// When the second attempt after a failed call is made: late enough to leave
/// Internet Identity most of the window to recover, early enough that a
/// five-minute notification still gets the attempt.
fn retry_at(now: u64, expires_at: u64) -> u64 {
    now + expires_at.saturating_sub(now) * 2 / 3
}

/// Where a notification stands, as one small row per notification, so a repeat
/// of a key finds it without walking the map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
struct Slot {
    #[n(0)]
    kind: u8,
    #[n(1)]
    lane: u8,
    #[n(2)]
    expires_at: u64,
    #[n(3)]
    due_at: u64,
    /// Who the notification is for.
    #[cbor(n(4), with = "codec::principal")]
    recipient: Principal,
}

impl Slot {
    fn key(&self, id: NotificationId) -> EntryKey {
        match self.kind {
            keys::WAITING => EntryKey::waiting(self.lane, self.expires_at, id),
            keys::PARKED => EntryKey::parked(self.due_at, id),
            keys::SENDING => EntryKey::sending(id),
            _ => EntryKey::accepted(self.expires_at, id),
        }
    }

    fn queued(&self) -> bool {
        self.kind == keys::WAITING || self.kind == keys::PARKED || self.kind == keys::SENDING
    }
}

/// A row of the entry map: a notification, where one stands, or its place in
/// the eviction order, which its key alone holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
enum Row {
    #[n(0)]
    Entry(#[n(0)] Entry),
    #[n(1)]
    Slot(#[n(0)] Slot),
    #[n(2)]
    Evictable,
}

/// The most a row encodes to: an entry with every number at its widest and the
/// longest principal, which `the_widest_row_fits_its_bound` measures.
const ROW_MAX_BYTES: u32 = 95;

impl Storable for Row {
    const BOUND: Bound = Bound::Bounded {
        max_size: ROW_MAX_BYTES,
        is_fixed_size: false,
    };

    fn to_bytes(&self) -> Cow<'_, [u8]> {
        Cow::Owned(encode(self))
    }

    fn into_bytes(self) -> Vec<u8> {
        encode(&self)
    }

    fn from_bytes(bytes: Cow<[u8]>) -> Self {
        decode(&bytes)
    }
}

/// The app's own text, held until a channel pulls it or it expires. Whether
/// it was dismissed is on its entry, so nothing that sends reads this back.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct StoredContent {
    #[n(0)]
    pub title: String,
    #[n(1)]
    pub body: Option<String>,
    /// A path on `notification_origin`, or an absolute url elsewhere.
    #[n(2)]
    pub url: Option<String>,
    #[n(3)]
    pub metadata: Option<Vec<(String, Value)>>,
}

/// Unbounded, so the map pages at a kilobyte instead of sizing every node for
/// the longest text an app might ever send, and text past a page spills into
/// pages of its own rather than being refused.
impl Storable for StoredContent {
    const BOUND: Bound = Bound::Unbounded;

    fn to_bytes(&self) -> Cow<'_, [u8]> {
        Cow::Owned(encode(self))
    }

    fn into_bytes(self) -> Vec<u8> {
        encode(&self)
    }

    fn from_bytes(bytes: Cow<[u8]>) -> Self {
        decode(&bytes)
    }
}

/// A row of the metrics map: an hour of the pipeline, keyed by its start, a
/// recent error, keyed from `ERROR_BASE` in the order it was last seen, or a
/// funnel, keyed from `FUNNEL_BASE`. Hour zero is the epoch, so never a bucket.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub enum MetricsRow {
    #[n(0)]
    Hour(#[n(0)] Bucket),
    /// A funnel an app named, and what became of what it labelled.
    #[n(1)]
    Funnel(#[n(0)] Funnel),
    #[n(2)]
    Error(#[n(0)] ErrorSeen),
}

/// Unbounded, because a bound would size every page for the longest funnel name
/// an app might name a campaign, where all but a handful of rows are an hour of
/// counters.
impl Storable for MetricsRow {
    const BOUND: Bound = Bound::Unbounded;

    fn to_bytes(&self) -> Cow<'_, [u8]> {
        Cow::Owned(encode(self))
    }

    fn into_bytes(self) -> Vec<u8> {
        encode(&self)
    }

    fn from_bytes(bytes: Cow<[u8]>) -> Self {
        decode(&bytes)
    }
}

/// An hour's row is keyed by its start in nanoseconds, so the funnels take the
/// top of the key space, which no hour reaches for another half a trillion
/// years.
const FUNNEL_BASE: u64 = u64::MAX - u16::MAX as u64 - 1;

/// The recent errors sit below the funnels, with room for four billion of
/// them to be seen before their keys would meet the funnels'.
const ERROR_BASE: u64 = FUNNEL_BASE - (1 << 32);

const fn funnel_row(funnel: u16) -> u64 {
    FUNNEL_BASE + funnel as u64
}

pub struct Store {
    entries: BTreeMap<EntryKey, Row, Memory>,
    content: BTreeMap<NotificationId, StoredContent, Memory>,
    rows: BTreeMap<u64, MetricsRow, Memory>,
    state: StableCell<OutboxState, Memory>,
    /// What Internet Identity accepts in one call, as it last said. Learned
    /// again after an upgrade.
    batch_limit: usize,
    /// Why sending is stopped, and since when. Found again after an upgrade by
    /// the first send.
    misconfigured: Option<MisconfiguredSince>,
    /// The id the next notification without a key gets. It starts at the time
    /// the canister starts, which is past every id an earlier install or
    /// version handed out unless it sent more than one per nanosecond.
    next_unkeyed_notification_id: u64,
    /// Errors waiting for the app's handler, oldest first.
    reports: VecDeque<ErrorSeen>,
    pauses: Pauses,
    /// The recipients of the batch out with Internet Identity, less any the
    /// app resumed since it went out: a refusal in its answer pauses only
    /// these. Only one batch is out at a time, and an upgrade waits for its
    /// answer, so this is not kept across one.
    recipients_out: BTreeSet<Principal>,
}

/// One occurrence of an error, before it is merged into the recent ones.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Occurrence {
    pub field: Option<String>,
    pub value: Option<String>,
    pub recipient: Option<Principal>,
    pub key: Option<String>,
    pub detail: String,
}

impl Occurrence {
    /// An error about the notification for `recipient`, with nothing the app
    /// gave to show.
    pub fn for_recipient(recipient: Principal, detail: impl Into<String>) -> Self {
        Self {
            recipient: Some(recipient),
            detail: detail.into(),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Event {
    Queued,
    Accepted,
    Opened,
    Deferred,
    Received,
    Dropped,
    Paused,
}

impl Store {
    /// Opens the store in its memories. The state cell is read first: where it
    /// holds no format, the three maps are started empty without reading what
    /// the memories held, and the cell takes [`STORAGE_FORMAT_VERSION`].
    ///
    /// # Panics
    ///
    /// Where the cell names a format this version does not know, which a
    /// later version wrote: reading its maps could not succeed, and starting
    /// them empty would discard them.
    pub fn new(manager: &MemoryManager<DefaultMemoryImpl>, memories: Memories, now: u64) -> Self {
        let mut state = StableCell::init(manager.get(memories.state), OutboxState::default());
        let format = state.get().storage_format_version;

        let (entries, content, rows, pauses) = match format {
            0 => {
                state.set(OutboxState {
                    storage_format_version: STORAGE_FORMAT_VERSION,
                    ..OutboxState::default()
                });
                (
                    BTreeMap::new(manager.get(memories.entries)),
                    BTreeMap::new(manager.get(memories.content)),
                    BTreeMap::new(manager.get(memories.metrics)),
                    BTreeMap::new(manager.get(memories.pauses)),
                )
            }
            STORAGE_FORMAT_VERSION => (
                BTreeMap::init(manager.get(memories.entries)),
                BTreeMap::init(manager.get(memories.content)),
                BTreeMap::init(manager.get(memories.metrics)),
                BTreeMap::init(manager.get(memories.pauses)),
            ),
            _ => panic!("storage format {format} is newer than this version reads"),
        };

        Self {
            entries,
            content,
            rows,
            state,
            batch_limit: BATCH_GUESS,
            misconfigured: None,
            next_unkeyed_notification_id: ids::keyless(now),
            reports: VecDeque::new(),
            pauses: Pauses::new(pauses, MAX_PAUSES),
            recipients_out: BTreeSet::new(),
        }
    }

    fn update_state(&mut self, change: impl FnOnce(&mut OutboxState)) {
        let mut state = *self.state.get();
        change(&mut state);
        self.state.set(state);
    }

    /// The funnel a notification names, whether or not it is ever queued, so a
    /// call the ceiling refuses still counts where the app asked it to.
    pub fn funnel_of(&mut self, notification: &Notification) -> u16 {
        match notification.funnel.as_deref() {
            Some(name) if !name.is_empty() => self.funnel_id(name),
            _ => 0,
        }
    }

    /// Adds a notification, already normalized, to expire at `expires_at`, or
    /// replaces the one its key already names. `None` when the capacity
    /// ceiling refused it, in which case nothing was evicted and a
    /// notification it would have replaced is as it was.
    pub fn add(
        &mut self,
        recipient: Principal,
        notification: Notification,
        expires_at: u64,
        capacity_bytes: u64,
        now: u64,
    ) -> Option<NotificationId> {
        self.sweep(now);

        let funnel = self.funnel_of(&notification);

        let id = match notification.key.as_deref() {
            Some(key) => ids::keyed(recipient, key),
            None => {
                let id = self.next_unkeyed_notification_id;
                self.next_unkeyed_notification_id = ids::keyless(id.wrapping_add(1));
                id
            }
        };

        let content = StoredContent {
            title: notification.title,
            body: notification.body,
            url: notification.url,
            metadata: notification.metadata,
        };
        let size = size_of_content(&content);

        // Replacing a notification frees what the old one held, so an app that
        // updates one key forever occupies one notification's worth of room.
        let old_size = self.entry_of(id).map_or(0, |(_, old)| old.size);
        let victims = self.plan_room(id, old_size, size, capacity_bytes)?;
        for victim in victims {
            self.evict(victim, now);
        }

        self.content.insert(id, content);
        self.update_state(|state| {
            state.stored_content_bytes =
                (state.stored_content_bytes + size).saturating_sub(old_size);
        });

        let mut has_earlier_delivery = false;
        match self.slot_of(id).map(|slot| slot.kind) {
            // Not yet with Internet Identity, so the entry stands, parked with
            // its retry state where it was refused: what this send brings is
            // content, and a window of its own.
            Some(keys::WAITING | keys::PARKED) => {
                self.rewindow(id, expires_at, size);
                return Some(id);
            }
            // Out with a batch or accepted, so Internet Identity has, or is
            // being given, a notification whose content has just changed. A
            // new send with state of its own replaces that one, and the answer
            // to the earlier attempt settles nothing. A device woken for the
            // earlier one may still pull this content.
            Some(_) => {
                self.unplace(id);
                has_earlier_delivery = true;
            }
            None => {}
        }

        let entry = Entry {
            id,
            recipient,
            lane: lane_of(notification.urgency) as u8,
            expires_at,
            due_at: now,
            retried: false,
            received: false,
            queued_hour: (now / HOUR) as u32,
            funnel,
            opened: false,
            size,
            dismissed: false,
            has_earlier_delivery,
            ii_hold_until: 0,
        };
        self.place(entry, keys::WAITING, entry.expires_at);

        Some(id)
    }

    /// When a notification that is not with Internet Identity yet is due to
    /// go: a time already passed for one waiting, its turn for one parked.
    pub fn pending_due_at(&self, id: NotificationId) -> Option<u64> {
        let (slot, entry) = self.entry_of(id)?;
        (slot.kind == keys::WAITING || slot.kind == keys::PARKED).then_some(entry.due_at)
    }

    /// The time Internet Identity's answer said a notification not with it
    /// yet waits for, which a resend does not move it before.
    pub fn ii_hold_until(&self, id: NotificationId) -> Option<u64> {
        let (slot, entry) = self.entry_of(id)?;
        (matches!(slot.kind, keys::WAITING | keys::PARKED) && entry.ii_hold_until > 0)
            .then_some(entry.ii_hold_until)
    }

    /// Whether a send to `recipient` at `now` is not queued, since Internet
    /// Identity refused them recently.
    pub fn is_paused(&self, recipient: Principal, now: u64) -> bool {
        self.pauses.is_paused(recipient, now)
    }

    /// When the recipient's pause ends, ended or not.
    pub fn pause_of(&self, recipient: Principal) -> Option<super::pauses::Pause> {
        self.pauses.get(recipient)
    }

    /// How many recipients have a pause, ended or not.
    pub fn num_pauses(&self) -> u64 {
        self.pauses.num_pauses()
    }

    /// Ends the recipient's pause, and keeps a refusal in the answer to the
    /// batch out now from starting another.
    pub fn resume(&mut self, recipient: Principal) {
        self.pauses.resume(recipient);
        self.recipients_out.remove(&recipient);
    }

    /// The batch out with Internet Identity has its answer applied.
    pub fn end_batch(&mut self) {
        self.recipients_out.clear();
    }

    /// Makes a notification that is not with Internet Identity yet due at
    /// `due_at`, or at its expiry where that comes first, as it can under a
    /// hold from Internet Identity: waiting where that is not after `now`, else
    /// parked as a retry is, so the flush that wakes for parked entries sends
    /// it then, or counts it expired unsent.
    pub fn reschedule(&mut self, id: NotificationId, due_at: u64, now: u64) {
        let Some((slot, mut entry)) = self.entry_of(id) else {
            return;
        };
        if slot.kind != keys::WAITING && slot.kind != keys::PARKED {
            return;
        }
        entry.due_at = due_at.min(entry.expires_at);
        if entry.due_at <= now {
            self.place(entry, keys::WAITING, entry.expires_at);
        } else {
            self.place(entry, keys::PARKED, entry.due_at);
        }
    }

    /// When the outbox next has something to do: now, where anything is
    /// waiting, or else the sooner of the soonest parked entry's turn and the
    /// soonest accepted entry's expiry, when its content goes. Nothing held, no
    /// answer.
    pub fn next_due(&self) -> Option<u64> {
        let waiting = (0..LANES).any(|lane| {
            self.entries
                .range(EntryKey::lane_start(lane)..=EntryKey::lane_end(lane))
                .next()
                .is_some()
        });
        if waiting {
            return Some(0);
        }

        let parked = self
            .entries
            .range(EntryKey::parked_start()..=EntryKey::parked_due_by(u64::MAX))
            .find_map(|row| match row.value() {
                Row::Entry(entry) => Some(entry.due_at),
                _ => None,
            });
        [parked, self.next_expiry()].into_iter().flatten().min()
    }

    /// When the soonest accepted notification expires, and its content goes.
    pub fn next_expiry(&self) -> Option<u64> {
        self.entries
            .range(EntryKey::accepted_start()..=EntryKey::accepted_expired_by(u64::MAX))
            .find_map(|row| match row.value() {
                Row::Entry(entry) => Some(entry.expires_at),
                _ => None,
            })
    }

    /// Returns parked entries to their lanes once they are due.
    pub fn promote(&mut self, now: u64) {
        let due: Vec<Entry> = self
            .entries
            .range(EntryKey::parked_start()..=EntryKey::parked_due_by(now))
            .filter_map(|row| match row.value() {
                Row::Entry(entry) => Some(entry),
                _ => None,
            })
            .collect();

        for entry in due {
            self.place(entry, keys::WAITING, entry.expires_at);
        }
    }

    /// A batch, in weighted cycles: `WEIGHTS[lane]` per lane per cycle, an
    /// empty lane donating its turns, soonest expiry leading its lane.
    pub fn take(&mut self, count: usize) -> Vec<Entry> {
        self.recipients_out.clear();
        let mut taken = Vec::new();
        let mut cursors: Vec<Option<EntryKey>> = (0..LANES)
            .map(|lane| Some(EntryKey::lane_start(lane)))
            .collect();

        while taken.len() < count {
            let mut progressed = false;

            for (lane, &weight) in WEIGHTS.iter().enumerate() {
                for _ in 0..weight {
                    if taken.len() >= count {
                        break;
                    }
                    let Some(from) = cursors[lane] else { break };

                    match self
                        .entries
                        .range(from..=EntryKey::lane_end(lane as u8))
                        .next()
                        .map(|row| row.into_pair())
                    {
                        Some((_, Row::Entry(entry))) => {
                            self.place(entry, keys::SENDING, 0);
                            self.recipients_out.insert(entry.recipient);
                            taken.push(entry);
                            progressed = true;
                        }
                        Some(_) | None => {
                            cursors[lane] = None;
                            break;
                        }
                    }
                }
            }

            if !progressed {
                break;
            }
        }

        taken
    }

    /// Internet Identity took it: nothing more to send, and its content waits
    /// there for a pull until it expires. Like every answer to a batch, it
    /// settles nothing for an entry a resend has since replaced.
    pub fn settle(&mut self, entry: &Entry) {
        if !self.is_out_with_batch(entry.id) {
            return;
        }
        self.hold(*entry);
    }

    /// Nothing left to send, and the content waits for a pull until it
    /// expires.
    fn hold(&mut self, entry: Entry) {
        self.place(entry, keys::ACCEPTED, entry.expires_at);
    }

    /// One more attempt, later in the notification's window. Where this was
    /// that attempt, the notification is given up on. One the app dismissed is
    /// not tried again: Internet Identity does not have it, so it is retired,
    /// and its cancellation is no drop.
    pub fn park(&mut self, mut entry: Entry, now: u64) {
        if !self.is_out_with_batch(entry.id) {
            return;
        }
        if self.is_dismissed(entry.id) {
            self.retire(entry.id);
            return;
        }
        if entry.retried {
            self.give_up(entry, None, now);
            return;
        }

        entry.retried = true;
        entry.due_at = retry_at(now, entry.expires_at);
        self.place(entry, keys::PARKED, entry.due_at);
    }

    /// Internet Identity cannot reach the recipient: they are paused, and this
    /// notification is given up on. One the app dismissed is retired, and its
    /// cancellation is no drop. The refusal is about the recipient, so they
    /// are paused even where a resend has since replaced the notification,
    /// which then stands, and not where the app resumed them while the batch
    /// was out.
    pub fn refuse(&mut self, entry: Entry, now: u64) {
        if self.recipients_out.contains(&entry.recipient) {
            self.pauses.refuse(entry.recipient, now);
        }
        if !self.is_out_with_batch(entry.id) {
            return;
        }
        if self.is_dismissed(entry.id) {
            self.retire(entry.id);
            return;
        }
        self.give_up(entry, None, now);
    }

    /// No attempt is left, or none could be made before the notification
    /// expires. A receipt or an open is evidence a channel showed
    /// it, so Internet Identity took one of its attempts and the reply was
    /// lost: it is settled, and counted, as accepted, and its content stays
    /// until it expires. Without either, it is dropped, and counted as dropped,
    /// and as `why` where the error that ended it is not already counted.
    fn give_up(&mut self, entry: Entry, why: Option<(ErrorKind, &str)>, now: u64) {
        if self.has_delivery_evidence(&entry) {
            self.record_for(&entry, Event::Accepted, 1);
            self.hold(entry);
            return;
        }
        self.record_for(&entry, Event::Dropped, 1);
        if let Some((kind, detail)) = why {
            self.record_error(
                now,
                kind,
                Occurrence::for_recipient(entry.recipient, detail),
            );
        }
        self.forget(entry.id);
    }

    /// Internet Identity asked for this one later, or the application's
    /// configuration refused its batch. Not a refusal of the notification, so
    /// it does not spend the second attempt, and it waits until the retry time,
    /// which a resend does not move earlier. A retry at or past its expiry
    /// could not be made, so it is given up on now. One the app dismissed is
    /// not tried again: Internet Identity does not have it, so it is retired.
    /// Where a resend has replaced it meanwhile, the replacement waits until
    /// the retry time instead, with its own content.
    pub fn defer(&mut self, mut entry: Entry, retry_after: u64, now: u64) {
        if !self.is_out_with_batch(entry.id) {
            self.hold_replacement(entry.id, retry_after);
            return;
        }
        if self.is_dismissed(entry.id) {
            self.retire(entry.id);
            return;
        }
        if retry_after >= entry.expires_at {
            let why = (
                ErrorKind::ExpiredUnsent,
                "a retry was asked for at or past its expiry",
            );
            self.give_up(entry, Some(why), now);
            return;
        }
        entry.due_at = retry_after;
        entry.ii_hold_until = retry_after;
        self.place(entry, keys::PARKED, entry.due_at);
    }

    /// Holds the notification a resend queued under `id` until `until`, which
    /// Internet Identity's answer to the one it replaced set, no earlier than
    /// it already was and no later than its expiry. Its content and window
    /// stay its own.
    fn hold_replacement(&mut self, id: NotificationId, until: u64) {
        let Some((slot, mut entry)) = self.entry_of(id) else {
            return;
        };
        if slot.kind != keys::WAITING && slot.kind != keys::PARKED {
            return;
        }
        entry.ii_hold_until = entry.ii_hold_until.max(until);
        entry.due_at = entry.due_at.max(until.min(entry.expires_at));
        self.place(entry, keys::PARKED, entry.due_at);
    }

    /// Nothing was enqueued; the entry goes back unchanged, or, where the app
    /// dismissed it meanwhile, is retired.
    pub fn requeue(&mut self, mut entry: Entry, now: u64) {
        if !self.is_out_with_batch(entry.id) {
            return;
        }
        if self.is_dismissed(entry.id) {
            self.retire(entry.id);
            return;
        }
        entry.due_at = now;
        self.place(entry, keys::WAITING, entry.expires_at);
    }

    /// What a batch may no longer be sent: anything past its expiry, which
    /// Internet Identity would refuse, and anything the app has since
    /// dismissed, which is retired. Only an expiry counts as a drop; a
    /// dismissal is the app getting what it asked for.
    pub fn sendable(&mut self, batch: Vec<Entry>, now: u64) -> (Vec<Entry>, usize) {
        let mut live = Vec::with_capacity(batch.len());
        let mut expired = 0;

        for entry in batch {
            // A dismissal first: one the app cancelled is no drop, whether or
            // not its window has closed since.
            if self.is_dismissed(entry.id) {
                self.retire(entry.id);
            } else if entry.expires_at <= now {
                // Its window closed with Internet Identity never having taken
                // it, which is the cohort it came in with losing one.
                self.record_for(&entry, Event::Dropped, 1);
                self.record_error(
                    now,
                    ErrorKind::ExpiredUnsent,
                    Occurrence::for_recipient(entry.recipient, "expired before it was sent"),
                );
                self.forget(entry.id);
                expired += 1;
            } else if self.content.contains_key(&entry.id) {
                live.push(entry);
            } else {
                self.unplace(entry.id);
            }
        }

        (live, expired)
    }

    /// Drops what an expired notification was still holding. Internet Identity
    /// will not pull content it can no longer deliver.
    pub fn sweep(&mut self, now: u64) {
        let expired: Vec<Entry> = self
            .entries
            .range(EntryKey::accepted_start()..=EntryKey::accepted_expired_by(now))
            .filter_map(|row| match row.value() {
                Row::Entry(entry) => Some(entry),
                _ => None,
            })
            .collect();

        for entry in expired {
            // Internet Identity held it and no channel ever showed it, which is
            // the delivery pipeline's quietest loss. One the app dismissed was
            // not meant to be shown.
            if !entry.received && !entry.opened && !entry.dismissed {
                self.record_for(&entry, Event::Dropped, 1);
                self.record_error(
                    now,
                    ErrorKind::ExpiredUnseen,
                    Occurrence::for_recipient(
                        entry.recipient,
                        "expired with no channel showing it",
                    ),
                );
            }
            self.forget(entry.id);
        }
    }

    /// The app says this no longer needs anyone's attention. One Internet
    /// Identity does not have, waiting or parked, is never sent, and is
    /// retired. One it has, or is being given, is marked dismissed: Internet Identity
    /// may wake a device for it, and the device that pulls it leaves it alone
    /// rather than showing it. Its content stays until it expires, or, for one
    /// out with a batch, until an answer that does not accept it retires it.
    pub fn dismiss(&mut self, recipient: Principal, key: &str) {
        let id = ids::keyed(recipient, key);
        let Some((slot, mut entry)) = self.entry_of(id) else {
            return;
        };
        entry.dismissed = true;
        self.entries.insert(slot.key(id), Row::Entry(entry));
        if slot.kind == keys::WAITING || slot.kind == keys::PARKED {
            self.retire(id);
        }
    }

    /// A dismissed notification that will not be sent: deleted, unless
    /// Internet Identity has an earlier send under its key, whose devices may
    /// still pull it. Then its content stays, marked dismissed, until it
    /// expires.
    fn retire(&mut self, id: NotificationId) {
        let Some((_, entry)) = self.entry_of(id) else {
            return;
        };
        if entry.has_earlier_delivery {
            self.hold(entry);
        } else {
            self.forget(id);
        }
    }

    /// Whether this is the first channel to report showing the notification.
    /// Every channel a recipient has is woken for it, so the report comes once
    /// per channel and the delivery is counted on the first. A notification
    /// past its expiry is gone, whether or not a sweep has removed it yet.
    pub fn mark_received(&mut self, id: NotificationId, now: u64) -> bool {
        let Some(slot) = self.live_slot_of(id, now) else {
            return false;
        };
        let Some(Row::Entry(mut entry)) = self.entries.get(&slot.key(id)) else {
            return false;
        };
        if entry.received {
            return false;
        }

        entry.received = true;
        self.place(entry, slot.kind, slot.due_at);
        self.record_for(&entry, Event::Received, 1);
        true
    }

    /// Whether this is the first time somebody acted on the notification.
    /// Counted once, like a delivery: several channels may show it, and the
    /// person opens it on one of them. Not once it has expired.
    pub fn mark_opened(&mut self, id: NotificationId, now: u64) -> bool {
        let Some(slot) = self.live_slot_of(id, now) else {
            return false;
        };
        let Some(Row::Entry(mut entry)) = self.entries.get(&slot.key(id)) else {
            return false;
        };
        if entry.opened {
            return false;
        }

        entry.opened = true;
        self.place(entry, slot.kind, slot.due_at);
        self.record_for(&entry, Event::Opened, 1);
        true
    }

    /// What a channel may pull: nothing once the notification has expired,
    /// whether or not a sweep has removed it yet.
    pub fn content_of(&self, id: NotificationId, now: u64) -> Option<Content> {
        let (slot, entry) = self.entry_of(id)?;
        if slot.expires_at <= now {
            return None;
        }
        let stored = self.content.get(&id)?;
        Some(Content {
            title: stored.title,
            body: stored.body,
            url: stored.url,
            metadata: stored.metadata,
            dismissed: entry.dismissed,
        })
    }

    /// Who this notification is for, for as long as there is one. Its slot
    /// goes when its content does, so content an app still holds always has a
    /// recipient to answer for it.
    pub fn recipient_of(&self, id: NotificationId) -> Option<Principal> {
        self.slot_of(id).map(|slot| slot.recipient)
    }

    /// `false` when there is no such notification to have received.
    pub fn holds(&self, id: NotificationId) -> bool {
        self.content.contains_key(&id)
    }

    /// Notifications waiting for Internet Identity to accept them.
    pub fn backlog(&self) -> u64 {
        self.state.get().num_notifications_awaiting_acceptance
    }

    /// What the content map holds, as the capacity ceiling counts it.
    pub fn stored_content_bytes(&self) -> u64 {
        self.state.get().stored_content_bytes
    }

    pub fn batch_limit(&self) -> usize {
        self.batch_limit
    }

    pub fn set_batch_limit(&mut self, limit: usize) {
        self.batch_limit = limit.max(1);
    }

    pub fn misconfigured(&self) -> Option<MisconfiguredSince> {
        self.misconfigured
    }

    pub fn note(&mut self, why: Misconfigured, now: u64) {
        if self.misconfigured.map(|since| since.why) == Some(why) {
            return;
        }
        self.misconfigured = Some(MisconfiguredSince { why, since: now });
    }

    /// Internet Identity took a batch, so nothing is misconfigured any more.
    pub fn clear_misconfigured(&mut self) {
        self.misconfigured = None;
    }

    /// Counts an event in the hour a notification came in, which is the hour it
    /// is counted in whenever its step happens, and in the funnel its app named.
    pub fn record_for(&mut self, entry: &Entry, event: Event, count: u64) {
        self.bump(u64::from(entry.queued_hour) * HOUR, event, count);
        if entry.funnel != 0 {
            self.bump(funnel_row(entry.funnel), event, count);
        }
    }

    /// Counts an event in the hour it happens, which for a notification coming
    /// in is the hour it belongs to.
    pub fn record(&mut self, now: u64, event: Event, count: u64) {
        self.bump(now - (now % HOUR), event, count);
    }

    /// The same count in a funnel row, for a notification whose label is known
    /// before its entry exists.
    pub fn record_in_funnel(&mut self, funnel: u16, event: Event, count: u64) {
        if funnel != 0 {
            self.bump(funnel_row(funnel), event, count);
        }
    }

    fn bump(&mut self, key: u64, event: Event, count: u64) {
        use Event::*;

        let mut row = match self.rows.get(&key) {
            Some(row) => row,
            // A funnel the app has forgotten is not brought back by a
            // notification still carrying it.
            None if key >= FUNNEL_BASE => return,
            None => MetricsRow::Hour(Bucket {
                start: key,
                ..Bucket::default()
            }),
        };

        let counts = match &mut row {
            MetricsRow::Hour(bucket) => &mut bucket.counts,
            MetricsRow::Funnel(funnel) => &mut funnel.counts,
            MetricsRow::Error(_) => return,
        };
        match event {
            Queued => counts.queued += count,
            Accepted => counts.accepted += count,
            Deferred => counts.deferred += count,
            Received => counts.received += count,
            Opened => counts.opened += count,
            Dropped => counts.dropped += count,
            Paused => counts.paused += count,
        }

        self.rows.insert(key, row);
        self.prune_hours();
    }

    fn prune_hours(&mut self) {
        while self.hour_rows() > KEEP_HOURS {
            let oldest = self.rows.range(..ERROR_BASE).next().map(|row| *row.key());
            match oldest {
                Some(hour) => {
                    self.rows.remove(&hour);
                }
                None => break,
            }
        }
    }

    /// Counts an error in the hour it happens, and keeps it among the recent
    /// ones: an exact repeat, the same kind with the same value, updates the
    /// entry it already has, which becomes the newest. What is kept is also
    /// queued for the app's handler.
    pub fn record_error(&mut self, now: u64, kind: ErrorKind, occurrence: Occurrence) {
        let hour = now - (now % HOUR);
        let mut bucket = match self.rows.get(&hour) {
            Some(MetricsRow::Hour(bucket)) => bucket,
            _ => Bucket {
                start: hour,
                ..Bucket::default()
            },
        };
        match bucket.errors.iter_mut().find(|(seen, _)| *seen == kind) {
            Some((_, count)) => *count += 1,
            None => bucket.errors.push((kind, 1)),
        }
        self.rows.insert(hour, MetricsRow::Hour(bucket));
        self.prune_hours();

        let value = occurrence.value.map(|value| clipped(&value));
        let repeat = self
            .rows
            .range(ERROR_BASE..FUNNEL_BASE)
            .find_map(|row| match row.value() {
                MetricsRow::Error(seen) if seen.kind == kind && seen.value == value => {
                    Some((*row.key(), seen))
                }
                _ => None,
            });
        let seen = match repeat {
            Some((key, seen)) => {
                self.rows.remove(&key);
                ErrorSeen {
                    field: occurrence.field,
                    recipient: occurrence.recipient,
                    key: occurrence.key.map(|key| clipped(&key)),
                    detail: clipped(&occurrence.detail),
                    last_at: now,
                    count: seen.count + 1,
                    ..seen
                }
            }
            None => ErrorSeen {
                kind,
                field: occurrence.field,
                value,
                recipient: occurrence.recipient,
                key: occurrence.key.map(|key| clipped(&key)),
                detail: clipped(&occurrence.detail),
                first_at: now,
                last_at: now,
                count: 1,
            },
        };

        let next = self
            .rows
            .range(ERROR_BASE..FUNNEL_BASE)
            .next_back()
            .map_or(ERROR_BASE, |row| *row.key() + 1);
        self.rows.insert(next, MetricsRow::Error(seen.clone()));
        while self.rows.range(ERROR_BASE..FUNNEL_BASE).count() > KEEP_ERRORS {
            let Some(oldest) = self
                .rows
                .range(ERROR_BASE..FUNNEL_BASE)
                .next()
                .map(|row| *row.key())
            else {
                break;
            };
            self.rows.remove(&oldest);
        }

        if self.reports.len() < KEEP_REPORTS {
            self.reports.push_back(seen);
        }
    }

    /// The last errors, newest first.
    pub fn recent_errors(&self) -> Vec<ErrorSeen> {
        let mut errors: Vec<ErrorSeen> = self
            .rows
            .range(ERROR_BASE..FUNNEL_BASE)
            .filter_map(|row| match row.value() {
                MetricsRow::Error(seen) => Some(seen),
                _ => None,
            })
            .collect();
        errors.reverse();
        errors
    }

    /// Whether errors are waiting for the app's handler.
    pub fn has_reports(&self) -> bool {
        !self.reports.is_empty()
    }

    /// The errors waiting for the app's handler, oldest first, which no longer
    /// wait.
    pub fn take_reports(&mut self) -> Vec<ErrorSeen> {
        self.reports.drain(..).collect()
    }

    pub fn hours(&self) -> Vec<Bucket> {
        self.rows
            .range(..ERROR_BASE)
            .filter_map(|row| match row.value() {
                MetricsRow::Hour(bucket) => Some(bucket),
                _ => None,
            })
            .collect()
    }

    fn hour_rows(&self) -> usize {
        self.rows.range(..ERROR_BASE).count()
    }

    pub fn funnels(&self) -> Vec<Funnel> {
        self.rows
            .range(FUNNEL_BASE..)
            .filter_map(|row| match row.value() {
                MetricsRow::Funnel(funnel) => Some(funnel),
                _ => None,
            })
            .collect()
    }

    /// The row this label counts in, opening one where the app has not used it
    /// before. `0` is no funnel at all.
    pub fn funnel_id(&mut self, name: &str) -> u16 {
        let mut next = funnel_row(1);
        for row in self.rows.range(FUNNEL_BASE..) {
            if let MetricsRow::Funnel(funnel) = row.value() {
                if funnel.name == name {
                    return (*row.key() - FUNNEL_BASE) as u16;
                }
            }
            next = *row.key() + 1;
        }
        if next > funnel_row(u16::MAX) {
            return 0;
        }

        self.rows.insert(
            next,
            MetricsRow::Funnel(Funnel {
                name: name.to_string(),
                ..Funnel::default()
            }),
        );
        (next - FUNNEL_BASE) as u16
    }

    /// Drops a funnel's row. What it counted goes with it, and notifications
    /// still carrying it are counted in their hour alone.
    pub fn forget_funnel(&mut self, name: &str) {
        let row = self
            .rows
            .range(FUNNEL_BASE..)
            .find_map(|row| match row.value() {
                MetricsRow::Funnel(funnel) if funnel.name == name => Some(*row.key()),
                _ => None,
            });
        if let Some(key) = row {
            self.rows.remove(&key);
        }
    }

    /// Carries the size of its new content, and a fresh window, to an entry
    /// that is still queued, leaving where it stands, when it is due and the
    /// lane it was queued in alone.
    ///
    /// An entry that has spent its second attempt keeps the window it was
    /// refused in, so a dormant recipient costs an app one round of refusals
    /// however often it repeats the key. Nothing refused a deferred entry, so a
    /// send that finds one waiting on Internet Identity's own timetable is
    /// given the window it asks for.
    fn rewindow(&mut self, id: NotificationId, expires_at: u64, size: u64) {
        let Some((slot, mut entry)) = self.entry_of(id) else {
            return;
        };
        entry.size = size;
        if !entry.retried {
            entry.expires_at = expires_at;
        }
        let at = match slot.kind {
            keys::PARKED => entry.due_at,
            _ => entry.expires_at,
        };
        self.place(entry, slot.kind, at);
    }

    /// Whether a channel reported showing or opening this notification, on
    /// the entry a batch carried or on the live one a report made while the
    /// batch was out updated.
    fn has_delivery_evidence(&self, entry: &Entry) -> bool {
        entry.received
            || entry.opened
            || self.slot_of(entry.id).is_some_and(|slot| {
                matches!(
                    self.entries.get(&slot.key(entry.id)),
                    Some(Row::Entry(live)) if live.received || live.opened
                )
            })
    }

    /// Whether this entry is out with a batch, so an answer to that batch is
    /// its own rather than one for an attempt a resend has since replaced.
    fn is_out_with_batch(&self, id: NotificationId) -> bool {
        self.slot_of(id)
            .is_some_and(|slot| slot.kind == keys::SENDING)
    }

    /// Whether the app dismissed this notification since it was sent, as its
    /// live entry says: a batch carries the entry as it was taken.
    fn is_dismissed(&self, id: NotificationId) -> bool {
        self.entry_of(id).is_some_and(|(_, entry)| entry.dismissed)
    }

    /// Where a notification stands, while it has not expired.
    fn live_slot_of(&self, id: NotificationId, now: u64) -> Option<Slot> {
        self.slot_of(id).filter(|slot| slot.expires_at > now)
    }

    /// Where a notification stands, and its entry there.
    fn entry_of(&self, id: NotificationId) -> Option<(Slot, Entry)> {
        let slot = self.slot_of(id)?;
        match self.entries.get(&slot.key(id)) {
            Some(Row::Entry(entry)) => Some((slot, entry)),
            _ => None,
        }
    }

    fn slot_of(&self, id: NotificationId) -> Option<Slot> {
        match self.entries.get(&EntryKey::slot(id)) {
            Some(Row::Slot(slot)) => Some(slot),
            _ => None,
        }
    }

    /// Puts an entry in one of the orders and records where it went. An entry
    /// coming back from a batch keeps the receipt and the open a channel
    /// reported, and the dismissal the app made, while the batch was being
    /// sent.
    fn place(&mut self, mut entry: Entry, kind: u8, at: u64) {
        let slot = Slot {
            kind,
            recipient: entry.recipient,
            lane: entry.lane,
            expires_at: entry.expires_at,
            due_at: at,
        };

        let was = self.slot_of(entry.id);
        if let Some(old) = was {
            if let Some(Row::Entry(previous)) = self.entries.remove(&old.key(entry.id)) {
                if let Some(key) = eviction_key(old.kind, &previous) {
                    self.entries.remove(&key);
                }
                if old.kind == keys::SENDING {
                    entry.received |= previous.received;
                    entry.opened |= previous.opened;
                    entry.dismissed |= previous.dismissed;
                }
            }
        }

        self.entries.insert(slot.key(entry.id), Row::Entry(entry));
        self.entries
            .insert(EntryKey::slot(entry.id), Row::Slot(slot));
        if let Some(key) = eviction_key(kind, &entry) {
            self.entries.insert(key, Row::Evictable);
        }
        self.count(was.is_some_and(|old| old.queued()), slot.queued());
    }

    /// Takes an entry out of every order it is in.
    fn unplace(&mut self, id: NotificationId) {
        let Some(slot) = self.slot_of(id) else { return };
        if let Some(Row::Entry(entry)) = self.entries.remove(&slot.key(id)) {
            if let Some(key) = eviction_key(slot.kind, &entry) {
                self.entries.remove(&key);
            }
        }
        self.entries.remove(&EntryKey::slot(id));
        self.count(slot.queued(), false);
    }

    fn count(&mut self, was_queued: bool, is_queued: bool) {
        if was_queued == is_queued {
            return;
        }
        self.update_state(|state| {
            state.num_notifications_awaiting_acceptance = if is_queued {
                state.num_notifications_awaiting_acceptance + 1
            } else {
                state
                    .num_notifications_awaiting_acceptance
                    .saturating_sub(1)
            };
        });
    }

    /// Takes a notification out of every order it is in, and its content
    /// with it.
    fn forget(&mut self, id: NotificationId) {
        let size = self.entry_of(id).map_or(0, |(_, entry)| entry.size);
        self.unplace(id);
        if self.content.remove(&id).is_some() {
            self.update_state(|state| {
                state.stored_content_bytes = state.stored_content_bytes.saturating_sub(size);
            });
        }
    }

    /// Makes room by deleting a notification. One no channel has shown is the
    /// cohort it came in with losing one, whether Internet Identity took it or
    /// not, and whether or not the app dismissed it.
    fn evict(&mut self, id: NotificationId, now: u64) {
        let Some((_, entry)) = self.entry_of(id) else {
            return;
        };
        if !entry.received && !entry.opened {
            self.record_for(&entry, Event::Dropped, 1);
            self.record_error(
                now,
                ErrorKind::Evicted,
                Occurrence::for_recipient(entry.recipient, "evicted to make room"),
            );
        }
        self.forget(id);
    }

    /// What to evict so `size` bytes of new content fit, in place of the
    /// `old_size` bytes `replaced` holds, without evicting `replaced` itself.
    /// Nothing is evicted here, so a send that cannot fit changes nothing.
    ///
    /// Victims come in eviction order, and only as many as the room takes:
    /// waiting and parked notifications no channel has shown first, the least
    /// urgent lane first and the soonest to expire within it; then, as a last
    /// resort, accepted ones and those a channel has shown, the soonest to
    /// expire first. A device that wakes late for one old accepted
    /// notification costs less than every device missing a new one, and
    /// accepted content is at most a day old. A batch out with Internet
    /// Identity is never evicted. `None` when evicting every candidate would
    /// still not make the room.
    fn plan_room(
        &self,
        replaced: NotificationId,
        old_size: u64,
        size: u64,
        capacity_bytes: u64,
    ) -> Option<Vec<NotificationId>> {
        let fits =
            |freed: u64| self.stored_content_bytes() + size <= capacity_bytes + old_size + freed;

        let mut victims = Vec::new();
        let mut freed = 0;
        for row in self
            .entries
            .range(EntryKey::eviction_start()..=EntryKey::eviction_end())
        {
            if fits(freed) {
                break;
            }
            let id = row.key().id();
            if id == replaced {
                continue;
            }
            freed += self.entry_of(id).map_or(0, |(_, entry)| entry.size);
            victims.push(id);
        }

        fits(freed).then_some(victims)
    }
}

/// Where an entry in `kind` stands in the eviction order: waiting and parked
/// ones no channel has shown by lane and expiry, accepted ones and those a
/// channel has shown as the last resort, and one out with a batch nowhere.
fn eviction_key(kind: u8, entry: &Entry) -> Option<EntryKey> {
    match kind {
        keys::SENDING => None,
        keys::WAITING | keys::PARKED if !entry.received && !entry.opened => {
            Some(EntryKey::evictable(entry.lane, entry.expires_at, entry.id))
        }
        _ => Some(EntryKey::last_resort(entry.expires_at, entry.id)),
    }
}

pub fn lane_of(urgency: Option<crate::types::Urgency>) -> usize {
    use crate::types::Urgency::*;

    match urgency.unwrap_or_default() {
        High => 0,
        Normal => 1,
        Low => 2,
        VeryLow => 3,
    }
}

/// Text an error keeps: the first `ERROR_TEXT_LIMIT` characters.
fn clipped(text: &str) -> String {
    text.chars().take(ERROR_TEXT_LIMIT).collect()
}

fn size_of_content(content: &StoredContent) -> u64 {
    (content.title.len()
        + content.body.as_ref().map_or(0, String::len)
        + content.url.as_ref().map_or(0, String::len)
        + content.metadata.as_deref().map_or(0, size_of_map)
        + 64) as u64
}

/// What every metadata value and every map entry costs on top of what it
/// holds, so metadata of many empty values counts for what storing it takes.
const METADATA_OVERHEAD_BYTES: usize = 8;

/// The bytes a map's names and values hold, all the way down.
fn size_of_map(entries: &[(String, Value)]) -> usize {
    entries
        .iter()
        .map(|(name, value)| METADATA_OVERHEAD_BYTES + name.len() + size_of_value(value))
        .sum()
}

fn size_of_value(value: &Value) -> usize {
    use Value::*;

    METADATA_OVERHEAD_BYTES
        + match value {
            Blob(bytes) => bytes.len(),
            Text(text) => text.len(),
            Nat(nat) => nat.0.to_bytes_le().len(),
            Int(int) => int.0.to_signed_bytes_le().len(),
            Array(values) => values.iter().map(size_of_value).sum(),
            Map(entries) => size_of_map(entries),
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Counts, Urgency};

    fn counts() -> Counts {
        // Distinct per field, so a transposed pair cannot round-trip.
        Counts {
            queued: 1,
            accepted: 2,
            received: 3,
            opened: 4,
            dropped: 5,
            deferred: 6,
            paused: 7,
        }
    }

    fn row_round_trip(row: MetricsRow) {
        assert_eq!(MetricsRow::from_bytes(row.to_bytes()), row);
    }

    #[test]
    fn an_hour_row_round_trips() {
        row_round_trip(MetricsRow::Hour(Bucket {
            start: 7 * HOUR,
            counts: counts(),
            errors: vec![(ErrorKind::TitleTooLong, 3), (ErrorKind::Evicted, 1)],
        }));
    }

    #[test]
    fn the_outbox_state_round_trips() {
        let state = OutboxState {
            storage_format_version: STORAGE_FORMAT_VERSION,
            stored_content_bytes: 3,
            num_notifications_awaiting_acceptance: 4,
        };
        assert_eq!(OutboxState::from_bytes(state.to_bytes()), state);
    }

    #[test]
    fn a_funnel_row_round_trips() {
        row_round_trip(MetricsRow::Funnel(Funnel {
            name: "checkout".into(),
            counts: counts(),
        }));
    }

    #[test]
    fn a_funnel_name_is_kept_whole() {
        let named = "🎯".repeat(400);
        let row = MetricsRow::Funnel(Funnel {
            name: named.clone(),
            counts: counts(),
        });

        let MetricsRow::Funnel(read) = MetricsRow::from_bytes(row.to_bytes()) else {
            panic!("a funnel row");
        };
        assert_eq!(read.name, named);
    }

    #[test]
    fn a_funnel_keeps_the_name_the_app_gave_it() {
        let mut store = store();
        let named = "spring campaign — 🌷 all of it, spelled out in full".repeat(20);

        let funnel = store.funnel_id(&named);

        assert_eq!(
            store
                .funnels()
                .into_iter()
                .find(|funnel| funnel.name == named)
                .map(|funnel| funnel.name),
            Some(named.clone()),
            "a name the app can no longer recognise is no label at all"
        );
        assert_eq!(store.funnel_id(&named), funnel, "and it is the same funnel");
    }

    #[test]
    fn a_slot_says_who_its_notification_is_for() {
        let row = Row::Slot(Slot {
            kind: keys::ACCEPTED,
            lane: 1,
            expires_at: 7,
            due_at: 9,
            recipient: Principal::from_slice(&[1, 2, 3]),
        });
        assert_eq!(Row::from_bytes(row.to_bytes()), row);
    }

    #[test]
    fn the_widest_row_fits_its_bound() {
        let widest = Row::Entry(Entry {
            id: u64::MAX,
            recipient: Principal::from_slice(&[u8::MAX; 29]),
            lane: u8::MAX,
            expires_at: u64::MAX,
            due_at: u64::MAX,
            retried: true,
            received: true,
            queued_hour: u32::MAX,
            funnel: u16::MAX,
            opened: true,
            size: u64::MAX,
            dismissed: true,
            has_earlier_delivery: true,
            ii_hold_until: u64::MAX,
        });
        let widest_slot = Row::Slot(Slot {
            kind: u8::MAX,
            lane: u8::MAX,
            expires_at: u64::MAX,
            due_at: u64::MAX,
            recipient: Principal::from_slice(&[u8::MAX; 29]),
        });

        assert_eq!(widest.to_bytes().len(), ROW_MAX_BYTES as usize);
        assert!(widest_slot.to_bytes().len() <= ROW_MAX_BYTES as usize);
    }

    fn round_trip(stored: StoredContent) {
        let bytes = stored.to_bytes();
        assert_eq!(StoredContent::from_bytes(bytes), stored);
    }

    #[test]
    fn content_round_trips() {
        round_trip(StoredContent {
            title: "New message".into(),
            body: Some("See you at six".into()),
            url: Some("/chats/7".into()),
            metadata: None,
        });
    }

    #[test]
    fn content_round_trips_without_a_url() {
        round_trip(StoredContent {
            title: "New message".into(),
            body: Some("See you at six".into()),
            url: None,
            metadata: None,
        });
    }

    #[test]
    fn an_empty_url_is_not_a_missing_one() {
        let empty = StoredContent {
            title: String::new(),
            body: Some(String::new()),
            url: Some(String::new()),
            metadata: None,
        };
        let missing = StoredContent {
            title: String::new(),
            body: Some(String::new()),
            url: None,
            metadata: None,
        };

        assert_ne!(empty.to_bytes(), missing.to_bytes());
        assert_eq!(
            StoredContent::from_bytes(empty.to_bytes()).url,
            Some(String::new())
        );
        assert_eq!(StoredContent::from_bytes(missing.to_bytes()).url, None);
    }

    #[test]
    fn content_round_trips_its_metadata() {
        round_trip(StoredContent {
            title: "New message".into(),
            body: Some("See you at six".into()),
            url: Some("/chats/7".into()),
            metadata: Some(every_kind_of_value()),
        });
    }

    /// One of each ICRC-3 value, nested.
    fn every_kind_of_value() -> Vec<(String, Value)> {
        vec![
            ("from".into(), Value::Text("alice".into())),
            ("avatar".into(), Value::Blob(vec![0, 1, 255])),
            ("unread".into(), Value::Nat(candid::Nat::from(12_u32))),
            ("offset".into(), Value::Int(candid::Int::from(-3))),
            (
                "thread".into(),
                Value::Array(vec![Value::Map(vec![(
                    "id".into(),
                    Value::Text("7".into()),
                )])]),
            ),
        ]
    }

    #[test]
    fn content_round_trips_metadata_without_a_url() {
        round_trip(StoredContent {
            title: "New message".into(),
            body: Some("See you at six".into()),
            url: None,
            metadata: Some(vec![("from".into(), Value::Text("alice".into()))]),
        });
    }

    #[test]
    fn empty_metadata_is_not_missing_metadata() {
        let content = |metadata| StoredContent {
            title: String::new(),
            body: Some(String::new()),
            url: None,
            metadata,
        };

        assert_eq!(
            StoredContent::from_bytes(content(Some(Vec::new())).to_bytes()).metadata,
            Some(Vec::new())
        );
        assert_eq!(
            StoredContent::from_bytes(content(None).to_bytes()).metadata,
            None
        );
    }

    #[test]
    fn content_round_trips_text_that_is_not_ascii() {
        round_trip(StoredContent {
            title: "Diner om zes? 🍝".into(),
            body: Some("Ja — tot dan".into()),
            url: Some("/chats/zes?q=één".into()),
            metadata: None,
        });
    }

    #[test]
    fn content_round_trips_past_a_page() {
        round_trip(StoredContent {
            title: "x".repeat(4_096),
            body: Some("y".repeat(16_384)),
            url: Some("z".repeat(1_024)),
            metadata: None,
        });
    }

    #[test]
    fn content_costs_its_own_length() {
        let stored = StoredContent {
            title: "ab".into(),
            body: Some("cde".into()),
            url: Some("f".into()),
            metadata: None,
        };

        // A byte for the array of fields, a byte ahead of each text and the
        // text itself. No metadata, the last field, costs nothing.
        assert_eq!(stored.to_bytes().len(), 1 + (1 + 2) + (1 + 3) + (1 + 1));
    }

    const HOUR: u64 = 3_600_000_000_000;
    const MINUTE: u64 = 60_000_000_000;
    const ROOMY: u64 = 1_000_000;
    const MEMORY_IDS: Memories = Memories {
        entries: MemoryId::new(0),
        content: MemoryId::new(1),
        metrics: MemoryId::new(2),
        state: MemoryId::new(3),
        pauses: MemoryId::new(4),
    };

    /// Off-canister, `DefaultMemoryImpl` is a plain vector, so the whole store
    /// runs in a test without a replica.
    fn store() -> Store {
        let manager = Box::leak(Box::new(MemoryManager::init(DefaultMemoryImpl::default())));
        Store::new(manager, MEMORY_IDS, 0)
    }

    /// Every acceptance the store has counted, in whichever hour.
    fn accepted(store: &Store) -> u64 {
        store
            .hours()
            .iter()
            .map(|bucket| bucket.counts.accepted)
            .sum()
    }

    /// Every drop the store has counted, in whichever hour.
    fn dropped(store: &Store) -> u64 {
        store
            .hours()
            .iter()
            .map(|bucket| bucket.counts.dropped)
            .sum()
    }

    fn alice() -> Principal {
        Principal::from_text("un4fu-tqaaa-aaaab-qadjq-cai").unwrap()
    }

    fn note(title: &str, key: Option<&str>, urgency: Option<Urgency>) -> Notification {
        Notification {
            title: title.into(),
            body: Some("body".into()),
            key: key.map(str::to_string),
            urgency,
            ..Default::default()
        }
    }

    #[test]
    fn the_same_key_replaces_rather_than_adds() {
        let mut store = store();
        let first = store.add(alice(), note("one", Some("k"), None), HOUR, ROOMY, 0);
        let second = store.add(alice(), note("two", Some("k"), None), HOUR, ROOMY, 0);

        assert_eq!(first, second);
        assert_eq!(store.content_of(first.unwrap(), 0).unwrap().title, "two");
        assert_eq!(store.take(10).len(), 1, "one entry, not two");
    }

    #[test]
    fn a_batch_comes_out_by_lane_weight_and_then_by_expiry() {
        let mut store = store();
        for i in 0..20 {
            store.add(
                alice(),
                note("campaign", Some(&format!("c{i}")), Some(Urgency::VeryLow)),
                HOUR + i,
                ROOMY,
                0,
            );
            store.add(
                alice(),
                note("urgent", Some(&format!("u{i}")), Some(Urgency::High)),
                HOUR + i,
                ROOMY,
                0,
            );
        }

        let batch = store.take(9);
        let urgent = batch.iter().filter(|entry| entry.lane == 0).count();
        assert_eq!((urgent, batch.len() - urgent), (8, 1), "weights are 8 : 1");

        let urgent_expiries: Vec<u64> = batch
            .iter()
            .filter(|entry| entry.lane == 0)
            .map(|entry| entry.expires_at)
            .collect();
        let mut sorted = urgent_expiries.clone();
        sorted.sort_unstable();
        assert_eq!(urgent_expiries, sorted, "soonest expiry leads its lane");
    }

    #[test]
    fn a_refusal_parks_inside_the_window_and_a_second_one_drops_it() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), 30 * HOUR, ROOMY, 0)
            .unwrap();

        let first = store.take(10);
        store.park(first[0], 0);
        assert_eq!(store.backlog(), 1, "parked, not dropped");

        store.promote(HOUR);
        assert!(store.take(10).is_empty(), "not due yet");

        store.promote(20 * HOUR);
        let second = store.take(10);
        assert_eq!(second.len(), 1);
        assert!(
            second[0].due_at < second[0].expires_at,
            "the attempt lands before the expiry it is for"
        );
        store.park(second[0], 20 * HOUR);
        assert!(
            store.content_of(id, 0).is_none(),
            "a second refusal drops it"
        );
        assert_eq!(store.backlog(), 0);
        assert_eq!(store.hours()[0].counts.dropped, 1, "counted once");
    }

    #[test]
    fn a_five_minute_notification_still_gets_its_second_attempt() {
        let five_minutes = 300_000_000_000;
        let due = retry_at(0, five_minutes);

        assert!(due > 0, "not immediately, or the attempt is the same call");
        assert!(due < five_minutes, "and not after it has expired");
    }

    #[test]
    fn the_ceiling_sheds_the_campaign_and_keeps_the_urgent() {
        let mut store = store();
        let tiny = 900;

        let campaign: Vec<NotificationId> = (0..20)
            .filter_map(|i| {
                store.add(
                    alice(),
                    note("campaign", Some(&format!("c{i}")), Some(Urgency::VeryLow)),
                    HOUR,
                    tiny,
                    0,
                )
            })
            .collect();
        let urgent = store
            .add(
                alice(),
                note("urgent", Some("u"), Some(Urgency::High)),
                HOUR,
                tiny,
                0,
            )
            .expect("room is made for it");

        let kept = campaign
            .iter()
            .filter(|id| store.content_of(**id, 0).is_some())
            .count();
        assert!(
            kept < campaign.len(),
            "the campaign paid for the room: {kept} of {} still held",
            campaign.len()
        );
        assert!(store.content_of(urgent, 0).is_some());
        assert_eq!(store.backlog() as usize, kept + 1, "what is shed is gone");
    }

    #[test]
    fn the_ceiling_sheds_by_lane_then_by_expiry_whether_waiting_or_parked() {
        // What one of these notifications costs, as the store counts it.
        let size = {
            let mut probe = store();
            probe.add(alice(), note("x", Some("probe"), None), HOUR, ROOMY, 0);
            probe.stored_content_bytes()
        };
        let mut store = store();
        let capacity = 4 * size;
        let add = |store: &mut Store, key: &str, urgency: Urgency, expires_at: u64| {
            store
                .add(
                    alice(),
                    note("x", Some(key), Some(urgency)),
                    expires_at,
                    capacity,
                    0,
                )
                .expect("room for it")
        };

        let parked = add(&mut store, "parked", Urgency::VeryLow, 2 * HOUR);
        let refused = store.take(10).pop().unwrap();
        store.defer(refused, MINUTE, 0);
        let soonest = add(&mut store, "soonest", Urgency::VeryLow, HOUR);
        let latest = add(&mut store, "latest", Urgency::VeryLow, 3 * HOUR);
        let normal = add(&mut store, "normal", Urgency::Normal, HOUR);

        let mut shed = Vec::new();
        for i in 0..4 {
            add(&mut store, &format!("urgent-{i}"), Urgency::High, HOUR);
            shed.extend(
                [soonest, parked, latest, normal]
                    .into_iter()
                    .filter(|id| !store.holds(*id) && !shed.contains(id))
                    .collect::<Vec<_>>(),
            );
        }

        assert_eq!(shed, vec![soonest, parked, latest, normal]);
        assert_eq!(store.backlog(), 4, "the urgent four");
    }

    #[test]
    fn a_deferral_to_or_past_the_expiry_drops_it_now() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();
        let entry = store.take(1).pop().unwrap();

        store.defer(entry, HOUR, 0);

        assert!(!store.holds(id));
        assert_eq!(store.backlog(), 0);
        assert_eq!(dropped(&store), 1);
        assert_eq!(store.next_due(), None, "nothing to wake for");
    }

    #[test]
    fn a_deferral_inside_the_window_waits_for_the_retry_time() {
        let mut store = store();
        store.add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0);
        let entry = store.take(1).pop().unwrap();

        store.defer(entry, HOUR - 1, 0);

        assert_eq!(store.next_due(), Some(HOUR - 1));
        assert_eq!(dropped(&store), 0);
    }

    #[test]
    fn a_receipt_during_the_second_attempt_settles_it_rather_than_dropping_it() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), 30 * HOUR, ROOMY, 0)
            .unwrap();
        let first = store.take(10).pop().unwrap();
        store.park(first, 0);
        store.promote(30 * HOUR - 1);
        let second = store.take(10).pop().unwrap();

        assert!(store.mark_received(id, 0), "a channel shows it mid-call");
        store.park(second, 30 * HOUR - 1);

        assert!(store.holds(id), "kept for the devices still to pull it");
        assert_eq!(store.backlog(), 0, "nothing left to send");
        assert_eq!(accepted(&store), 1, "and counted as taken");
        store.sweep(30 * HOUR);
        assert!(!store.holds(id), "until it expires");
        assert_eq!(store.hours()[0].counts.dropped, 0);
    }

    #[test]
    fn an_open_during_the_second_attempt_settles_it_as_accepted() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), 30 * HOUR, ROOMY, 0)
            .unwrap();
        let first = store.take(10).pop().unwrap();
        store.park(first, 0);
        store.promote(30 * HOUR - 1);
        let second = store.take(10).pop().unwrap();

        assert!(store.mark_opened(id, 0), "somebody acts on it mid-call");
        store.park(second, 30 * HOUR - 1);

        assert!(store.holds(id));
        assert_eq!(store.backlog(), 0);
        assert_eq!(accepted(&store), 1);
        store.sweep(30 * HOUR);
        assert_eq!(dropped(&store), 0, "an open is a delivery");
    }

    /// A notification that costs exactly `bytes` toward the ceiling: its
    /// title, and the fixed cost of 64.
    fn sized(key: &str, bytes: u64) -> Notification {
        Notification {
            title: "x".repeat(bytes as usize - 64),
            key: Some(key.into()),
            ..Default::default()
        }
    }

    #[test]
    fn accepted_content_is_evicted_only_when_nothing_else_makes_room() {
        let mut store = store();
        let capacity = 156;
        let accepted = store
            .add(alice(), sized("accepted", 90), HOUR, capacity, 0)
            .unwrap();
        let batch = store.take(10).pop().unwrap();
        store.settle(&batch);
        let parked = store
            .add(alice(), sized("parked", 66), HOUR, capacity, 0)
            .unwrap();
        let refused = store.take(10).pop().unwrap();
        store.park(refused, 0);

        let new = store
            .add(alice(), sized("new", 80), HOUR, capacity, 0)
            .expect("room is made for it");

        assert!(!store.holds(parked), "the parked one goes first");
        assert!(
            !store.holds(accepted),
            "and the accepted one when that is not enough"
        );
        assert!(store.holds(new));
        assert_eq!(store.stored_content_bytes(), 80);
    }

    #[test]
    fn a_send_that_cannot_fit_evicts_nothing() {
        let mut store = store();
        let capacity = 156;
        store.add(alice(), sized("sending", 90), HOUR, capacity, 0);
        let _out_with_a_batch = store.take(10);
        let parked = store
            .add(alice(), sized("parked", 66), HOUR, capacity, 0)
            .unwrap();
        let refused = store.take(10).pop().unwrap();
        store.park(refused, 0);

        assert!(store
            .add(alice(), sized("new", 80), HOUR, capacity, 0)
            .is_none());

        assert!(store.holds(parked), "evicting it alone would not make room");
        assert_eq!(store.stored_content_bytes(), 156);
    }

    #[test]
    fn a_replacement_counts_its_old_size_once_and_is_never_its_own_victim() {
        let mut store = store();
        let capacity = 132;
        let replaced = store
            .add(alice(), sized("replaced", 66), HOUR, capacity, 0)
            .unwrap();
        let other = store
            .add(alice(), sized("other", 66), HOUR, capacity, 0)
            .unwrap();

        store
            .add(alice(), sized("replaced", 100), HOUR, capacity, 0)
            .expect("room is made for it");

        assert!(!store.holds(other));
        assert_eq!(
            store
                .content_of(replaced, 0)
                .map(|content| content.title.len()),
            Some(100 - 64)
        );
        assert_eq!(store.stored_content_bytes(), 100);
    }

    #[test]
    fn a_refused_replacement_leaves_the_old_content_and_its_count() {
        let mut store = store();
        let capacity = 132;
        let replaced = store
            .add(alice(), sized("replaced", 66), HOUR, capacity, 0)
            .unwrap();
        let refused = store.take(10).pop().unwrap();
        store.park(refused, 0);
        store.add(alice(), sized("sending", 66), HOUR, capacity, 0);
        let _out_with_a_batch = store.take(10);

        assert!(store
            .add(alice(), sized("replaced", 140), HOUR, capacity, 0)
            .is_none());

        assert_eq!(
            store
                .content_of(replaced, 0)
                .map(|content| content.title.len()),
            Some(66 - 64)
        );
        assert_eq!(store.stored_content_bytes(), 132);
    }

    /// Every notification not out with a batch has one row in the eviction
    /// order, at the key its entry gives, and nothing else has one.
    fn assert_eviction_order_matches(store: &Store) {
        let mut expected: Vec<EntryKey> = store
            .entries
            .range(EntryKey::slot(0)..=EntryKey::slot(u64::MAX))
            .filter_map(|row| match row.value() {
                Row::Slot(slot) => {
                    let id = row.key().id();
                    match store.entries.get(&slot.key(id)) {
                        Some(Row::Entry(entry)) => eviction_key(slot.kind, &entry),
                        _ => panic!("a slot without its entry"),
                    }
                }
                _ => None,
            })
            .collect();
        expected.sort_by_key(|key| key.to_bytes().into_owned());
        let actual: Vec<EntryKey> = store
            .entries
            .range(EntryKey::eviction_start()..=EntryKey::eviction_end())
            .map(|row| *row.key())
            .collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn the_eviction_order_follows_every_move() {
        let mut store = store();
        let add = |store: &mut Store, key: &str, expires_at: u64, now: u64| {
            store
                .add(alice(), note(key, Some(key), None), expires_at, ROOMY, now)
                .unwrap()
        };

        let shown = add(&mut store, "shown", HOUR, 0);
        let parked = add(&mut store, "parked", 2 * HOUR, 0);
        let deferred = add(&mut store, "deferred", 2 * HOUR, 0);
        let accepted = add(&mut store, "accepted", HOUR, 0);
        assert_eviction_order_matches(&store);

        let batch = store.take(10);
        assert_eviction_order_matches(&store);
        for entry in batch {
            match entry.id {
                id if id == parked => store.park(entry, 0),
                id if id == deferred => store.defer(entry, MINUTE, 0),
                id if id == accepted => store.settle(&entry),
                _ => store.requeue(entry, 0),
            }
        }
        assert_eviction_order_matches(&store);

        assert!(store.mark_received(shown, 0));
        assert!(store.mark_opened(accepted, 0));
        add(&mut store, "parked", 3 * HOUR, MINUTE);
        add(&mut store, "shown", 3 * HOUR, MINUTE);
        add(&mut store, "accepted", 3 * HOUR, MINUTE);
        store.dismiss(alice(), "deferred");
        assert_eviction_order_matches(&store);

        store.promote(MINUTE);
        let retry = store.take(10);
        let (live, _) = store.sendable(retry, MINUTE);
        for entry in live {
            store.settle(&entry);
        }
        assert_eviction_order_matches(&store);

        store.sweep(4 * HOUR);
        assert_eviction_order_matches(&store);
    }

    #[test]
    fn a_notification_a_channel_has_shown_is_evicted_only_as_a_last_resort() {
        let mut store = store();
        let capacity = 132;
        let mut shown_note = sized("shown", 66);
        shown_note.urgency = Some(Urgency::VeryLow);
        let shown = store.add(alice(), shown_note, HOUR, capacity, 0).unwrap();
        assert!(store.mark_received(shown, 0));
        let mut urgent_note = sized("urgent", 66);
        urgent_note.urgency = Some(Urgency::High);
        let urgent = store.add(alice(), urgent_note, HOUR, capacity, 0).unwrap();

        store
            .add(alice(), sized("new", 66), HOUR, capacity, 0)
            .expect("room is made for it");

        assert!(store.holds(shown), "a device may still pull it");
        assert!(!store.holds(urgent));
    }

    #[test]
    fn metadata_counts_toward_the_ceiling() {
        let mut store = store();
        // Room for the notification on its own, and not for its metadata too.
        let tiny = 100;

        // A hundred and four bytes, most of them nested two levels down.
        let heavy = Notification {
            metadata: Some(vec![(
                "m".into(),
                Value::Array(vec![Value::Map(vec![(
                    "n".into(),
                    Value::Text("m".repeat(62)),
                )])]),
            )]),
            ..note("x", Some("x"), None)
        };
        assert!(store.add(alice(), heavy, HOUR, tiny, 0).is_none());
        assert!(store
            .add(alice(), note("x", Some("x"), None), HOUR, tiny, 0)
            .is_some());
        assert_eq!(
            store.stored_content_bytes(),
            1 + 4 + 64,
            "title, body and the fixed cost"
        );
    }

    #[test]
    fn metadata_costs_every_name_and_value_it_holds() {
        // from + alice, avatar + three bytes, unread + one byte, offset + one
        // byte, thread + id + 7, and eight bytes for each of the six map
        // entries and seven values.
        assert_eq!(
            size_of_map(&every_kind_of_value()),
            9 + 9 + 7 + 7 + 9 + 8 * (6 + 7)
        );
    }

    #[test]
    fn metadata_of_many_empty_values_counts_what_storing_them_takes() {
        let mut store = store();
        let room = 1_000;
        let wide = |key: &str, value: Value| Notification {
            metadata: Some(vec![("m".into(), value)]),
            ..note("x", Some(key), None)
        };

        assert!(store
            .add(
                alice(),
                wide("array", Value::Array(vec![Value::Text(String::new()); 200])),
                HOUR,
                room,
                0,
            )
            .is_none());
        assert!(store
            .add(
                alice(),
                wide(
                    "map",
                    Value::Map(vec![(String::new(), Value::Blob(Vec::new())); 100])
                ),
                HOUR,
                room,
                0,
            )
            .is_none());
        assert!(store
            .add(alice(), note("x", Some("x"), None), HOUR, room, 0)
            .is_some());
    }

    #[test]
    fn a_number_costs_its_little_endian_or_twos_complement_bytes() {
        let nat = |value: candid::Nat| size_of_value(&Value::Nat(value)) - METADATA_OVERHEAD_BYTES;
        let int = |value: candid::Int| size_of_value(&Value::Int(value)) - METADATA_OVERHEAD_BYTES;
        let large = candid::Nat(candid::Nat::from(1_u8).0 << (8 * 4_096_usize));
        let half = candid::Int::from(large.clone()) / candid::Int::from(2);
        let one = || candid::Int::from(1);

        assert_eq!(nat(0_u8.into()), 1);
        assert_eq!(nat(255_u8.into()), 1);
        assert_eq!(nat(256_u16.into()), 2);
        assert_eq!(nat(65_535_u16.into()), 2);
        assert_eq!(nat(65_536_u32.into()), 3);
        assert_eq!(nat(u64::MAX.into()), 8);
        assert_eq!(nat(candid::Nat::from(u64::MAX) + 1_u8), 9);
        assert_eq!(nat(large.clone() - 1_u8), 4_096);
        assert_eq!(nat(large), 4_097);

        assert_eq!(int(0.into()), 1);
        assert_eq!(int(127.into()), 1);
        assert_eq!(int(128.into()), 2);
        assert_eq!(int((-128).into()), 1);
        assert_eq!(int((-129).into()), 2);
        assert_eq!(int(32_767.into()), 2);
        assert_eq!(int((-32_768).into()), 2);
        assert_eq!(int(i64::MAX.into()), 8);
        assert_eq!(int(i64::MIN.into()), 8);
        assert_eq!(int(candid::Int::from(i64::MAX) + one()), 9);
        assert_eq!(int(candid::Int::from(i64::MIN) - one()), 9);
        assert_eq!(int(half.clone() - one()), 4_096);
        assert_eq!(int(half.clone()), 4_097);
        assert_eq!(int(candid::Int::from(0) - half.clone()), 4_096);
        assert_eq!(int(candid::Int::from(0) - half - one()), 4_097);
    }

    #[test]
    fn a_deferral_does_not_spend_the_second_attempt() {
        let mut store = store();
        store.add(alice(), note("x", Some("k"), None), 30 * HOUR, ROOMY, 0);

        let first = store.take(10);
        store.defer(first[0], 2 * HOUR, 0);
        store.promote(2 * HOUR);

        let deferred = store.take(10);
        assert_eq!(deferred.len(), 1, "a deferral comes back when asked for");
        store.park(deferred[0], 2 * HOUR);
        assert_eq!(store.backlog(), 1, "the attempt is still there");

        store.promote(30 * HOUR);
        let last = store.take(10);
        store.park(last[0], 25 * HOUR);
        assert_eq!(store.backlog(), 0, "and only one of them");
    }

    #[test]
    fn a_misconfiguration_is_reported_until_it_is_cleared() {
        let mut store = store();
        store.note(Misconfigured::NotListedFrontend, HOUR);
        store.note(Misconfigured::NotListedFrontend, 2 * HOUR);
        assert_eq!(
            store.misconfigured(),
            Some(MisconfiguredSince {
                why: Misconfigured::NotListedFrontend,
                since: HOUR,
            }),
            "since the first time it was seen"
        );

        store.clear_misconfigured();
        assert_eq!(store.misconfigured(), None);
    }

    #[test]
    fn accepted_content_goes_when_the_notification_expires() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();

        let batch = store.take(10);
        store.settle(&batch[0]);
        assert_eq!(store.backlog(), 0, "accepted is not backlog");

        store.sweep(HOUR - 1);
        assert!(store.holds(id), "a channel may still pull it");

        store.sweep(HOUR);
        assert!(!store.holds(id), "nothing will pull it now");
    }

    #[test]
    fn a_dismissed_notification_not_yet_sent_is_deleted() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();
        store.dismiss(alice(), "k");

        assert!(!store.holds(id), "entry and content go");
        assert!(store.recipient_of(id).is_none(), "and its slot");
        assert!(store.take(10).is_empty(), "never sent");
        assert_eq!(store.backlog(), 0);
        assert_eq!(store.stored_content_bytes(), 0);
        assert_eq!(dropped(&store), 0, "a dismissal is not a delivery failure");
    }

    #[test]
    fn a_dismissed_parked_notification_is_deleted() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();
        let first = store.take(10).pop().unwrap();
        store.park(first, 0);

        store.dismiss(alice(), "k");

        assert!(!store.holds(id));
        assert_eq!(store.backlog(), 0);
        assert_eq!(store.next_due(), None, "nothing to wake for");
        assert_eq!(dropped(&store), 0);
    }

    #[test]
    fn a_notification_dismissed_while_out_with_a_batch_is_deleted_when_not_accepted() {
        for answer in ["deferred", "refused", "too many"] {
            let mut store = store();
            let id = store
                .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
                .unwrap();
            let entry = store.take(10).pop().unwrap();

            store.dismiss(alice(), "k");
            assert!(store.holds(id), "{answer}: kept until the answer");
            match answer {
                "deferred" => store.defer(entry, MINUTE, 0),
                "refused" => store.park(entry, 0),
                _ => store.requeue(entry, 0),
            }

            assert!(!store.holds(id), "{answer}: deleted");
            assert_eq!(store.backlog(), 0, "{answer}");
            assert_eq!(store.stored_content_bytes(), 0, "{answer}");
            assert_eq!(dropped(&store), 0, "{answer}");
        }
    }

    #[test]
    fn an_expired_notification_is_dropped_rather_than_sent() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();

        let batch = store.take(10);
        let (live, expired) = store.sendable(batch, HOUR);

        assert!(live.is_empty());
        assert_eq!(expired, 1);
        assert!(!store.holds(id));
        assert_eq!(store.backlog(), 0);
    }

    #[test]
    fn hours_accumulate_and_the_ring_keeps_a_month() {
        let mut store = store();
        store.record(5 * HOUR + 1, Event::Queued, 3);
        store.record(5 * HOUR + 2_000, Event::Accepted, 2);

        let hours = store.hours();
        assert_eq!(hours.len(), 1);
        assert_eq!((hours[0].counts.queued, hours[0].counts.accepted), (3, 2));
        assert_eq!(hours[0].start, 5 * HOUR);

        for hour in 0..800u64 {
            store.record(hour * HOUR, Event::Queued, 1);
        }
        let ring = store.hours();
        assert_eq!(ring.len(), KEEP_HOURS);
        assert_eq!(ring[0].start, 80 * HOUR, "the oldest hours went");
        assert_eq!(ring[KEEP_HOURS - 1].start, 799 * HOUR);
    }

    #[test]
    fn nothing_is_lost_across_a_reopen() {
        let manager = Box::leak(Box::new(MemoryManager::init(DefaultMemoryImpl::default())));
        let id = {
            let mut store = Store::new(manager, MEMORY_IDS, 0);
            store.add(alice(), note("pending", Some("k"), None), HOUR, ROOMY, 0);
            store.record(HOUR, Event::Queued, 1);
            store.set_batch_limit(17);
            ids::keyed(alice(), "k")
        };

        let reopened = Store::new(manager, MEMORY_IDS, 0);
        assert!(reopened.content_of(id, 0).is_some(), "content survives");
        assert_eq!(reopened.backlog(), 1, "the outbox survives");
        assert_eq!(
            reopened.stored_content_bytes(),
            size_of_content(&reopened.content.get(&id).unwrap()),
            "and what it holds"
        );
        assert_eq!(reopened.hours().len(), 1, "metrics survive");
        assert_eq!(
            reopened.batch_limit(),
            BATCH_GUESS,
            "the limit is learned again"
        );
    }

    /// A row as 0.1.x bounded the entry map, so a test can write that map.
    struct EarlierRow(Vec<u8>);

    impl Storable for EarlierRow {
        const BOUND: Bound = Bound::Bounded {
            max_size: 66,
            is_fixed_size: false,
        };

        fn to_bytes(&self) -> Cow<'_, [u8]> {
            Cow::Borrowed(&self.0)
        }

        fn into_bytes(self) -> Vec<u8> {
            self.0
        }

        fn from_bytes(bytes: Cow<[u8]>) -> Self {
            Self(bytes.into_owned())
        }
    }

    /// A value as 0.1.x left content and metrics unbounded.
    struct EarlierValue(Vec<u8>);

    impl Storable for EarlierValue {
        const BOUND: Bound = Bound::Unbounded;

        fn to_bytes(&self) -> Cow<'_, [u8]> {
            Cow::Borrowed(&self.0)
        }

        fn into_bytes(self) -> Vec<u8> {
            self.0
        }

        fn from_bytes(bytes: Cow<[u8]>) -> Self {
            Self(bytes.into_owned())
        }
    }

    #[test]
    fn maps_a_0_1_release_wrote_are_started_empty_without_being_read() {
        let manager = Box::leak(Box::new(MemoryManager::init(DefaultMemoryImpl::default())));
        let id = ids::keyed(alice(), "k");
        let who = alice().as_slice().to_vec();

        // An entry, its content and the counters, laid out as 0.1.x wrote them.
        let mut entry = vec![0];
        entry.extend_from_slice(&id.to_be_bytes());
        entry.extend_from_slice(&HOUR.to_be_bytes());
        entry.extend_from_slice(&0_u64.to_be_bytes());
        entry.extend_from_slice(&[1, 0, who.len() as u8]);
        entry.extend_from_slice(&who);
        let mut content = Vec::new();
        for text in [&b"title"[..], &b"body"[..]] {
            content.extend_from_slice(&(text.len() as u32).to_be_bytes());
            content.extend_from_slice(text);
        }
        content.extend_from_slice(&u32::MAX.to_be_bytes());
        let mut counters = vec![1];
        for counter in [1_u64, 2, 75, 1_000, 1] {
            counters.extend_from_slice(&counter.to_be_bytes());
        }
        counters.push(0);

        BTreeMap::<EntryKey, EarlierRow, Memory>::init(manager.get(MEMORY_IDS.entries))
            .insert(EntryKey::waiting(1, HOUR, id), EarlierRow(entry));
        BTreeMap::<NotificationId, EarlierValue, Memory>::init(manager.get(MEMORY_IDS.content))
            .insert(id, EarlierValue(content));
        BTreeMap::<u64, EarlierValue, Memory>::init(manager.get(MEMORY_IDS.metrics))
            .insert(u64::MAX, EarlierValue(counters));

        let mut store = Store::new(manager, MEMORY_IDS, 0);

        assert_eq!(
            store.state.get().storage_format_version,
            STORAGE_FORMAT_VERSION
        );
        assert_eq!(store.backlog(), 0);
        assert_eq!(store.stored_content_bytes(), 0);
        assert!(store.content_of(id, 0).is_none());
        assert!(store.hours().is_empty());
        assert!(store
            .add(alice(), note("new", Some("k"), None), HOUR, ROOMY, 0)
            .is_some());
        assert_eq!(store.take(10).len(), 1, "sending works");
        assert_eq!(
            Store::new(manager, MEMORY_IDS, 0).backlog(),
            1,
            "and the next upgrade reads it back"
        );
    }

    #[test]
    fn a_deferred_entry_takes_the_window_of_the_send_that_finds_it() {
        let mut store = store();
        let id = store
            .add(alice(), note("one", Some("k"), None), 2 * MINUTE, ROOMY, 0)
            .unwrap();
        let entry = store.take(1).pop().unwrap();
        store.defer(entry, MINUTE, 0);

        store.add(
            alice(),
            note("two", Some("k"), None),
            5 * MINUTE,
            ROOMY,
            MINUTE / 2,
        );

        assert_eq!(store.next_due(), Some(MINUTE), "at the retry time");
        store.promote(3 * MINUTE);
        let batch = store.take(1);
        let (live, expired) = store.sendable(batch, 3 * MINUTE);
        assert_eq!(
            expired, 0,
            "the second send is not stuck with the first window"
        );
        assert_eq!(live.len(), 1);
        assert_eq!(store.content_of(id, 0).unwrap().title, "two");
    }

    #[test]
    fn a_refused_entry_keeps_the_window_it_was_refused_in() {
        let mut store = store();
        store.add(alice(), note("one", Some("k"), None), MINUTE, ROOMY, 0);
        let entry = store.take(1).pop().unwrap();
        store.park(entry, 0);

        store.add(
            alice(),
            note("two", Some("k"), None),
            5 * MINUTE,
            ROOMY,
            MINUTE,
        );
        store.promote(MINUTE);

        let batch = store.take(1);
        let (live, expired) = store.sendable(batch, MINUTE + 1);
        assert_eq!(
            (live.len(), expired),
            (0, 1),
            "one round of refusals, no more"
        );
    }

    #[test]
    fn nothing_queued_is_nothing_to_wake_for() {
        let mut store = store();
        assert_eq!(store.next_due(), None);

        store.add(alice(), note("one", Some("k"), None), HOUR, ROOMY, 0);
        assert_eq!(store.next_due(), Some(0), "waiting, so now");

        let entry = store.take(1).pop().unwrap();
        store.defer(entry, 3 * MINUTE, 0);
        assert_eq!(store.next_due(), Some(3 * MINUTE), "when II asked");
    }

    #[test]
    fn a_step_counts_in_the_hour_the_notification_came_in() {
        let mut store = store();
        store.record(0, Event::Queued, 1);
        store.add(alice(), note("one", Some("k"), None), 2 * HOUR, ROOMY, 0);
        let entry = store.take(1).pop().unwrap();

        // Accepted an hour after it was queued, which is a different bucket.
        store.record_for(&entry, Event::Accepted, 1);

        let hours = store.hours();
        assert_eq!(hours.len(), 1, "one cohort, not two");
        assert_eq!((hours[0].counts.queued, hours[0].counts.accepted), (1, 1));
    }

    #[test]
    fn a_notification_past_its_expiry_reads_as_gone_before_any_sweep() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();
        let entry = store.take(1).pop().unwrap();
        store.settle(&entry);

        assert!(store.content_of(id, HOUR - 1).is_some());
        assert!(store.content_of(id, HOUR).is_none(), "no content");
        assert!(!store.mark_received(id, HOUR), "no receipt");
        assert!(!store.mark_opened(id, HOUR), "no open");
        assert!(store.hours().is_empty(), "nothing counted");
    }

    #[test]
    fn accepted_content_is_something_to_wake_for_when_it_expires() {
        let mut store = store();
        store.add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0);
        let entry = store.take(1).pop().unwrap();
        store.settle(&entry);

        assert_eq!(store.next_due(), Some(HOUR), "to free its room");

        store.add(alice(), note("y", Some("j"), None), 3 * HOUR, ROOMY, 0);
        let parked = store.take(1).pop().unwrap();
        store.defer(parked, 2 * HOUR, 0);
        assert_eq!(store.next_due(), Some(HOUR), "the sooner of the two");
    }

    #[test]
    fn a_delivery_counts_once_however_many_channels_show_it() {
        let mut store = store();
        let id = store
            .add(alice(), note("one", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();

        assert!(store.mark_received(id, 0), "the first channel to report it");
        assert!(
            !store.mark_received(id, 0),
            "the second is the same delivery"
        );
    }

    #[test]
    fn a_notification_no_channel_ever_showed_is_a_drop() {
        let mut store = store();
        store.add(alice(), note("one", Some("k"), None), HOUR, ROOMY, 0);
        let entry = store.take(1).pop().unwrap();
        store.settle(&entry);

        store.sweep(HOUR);

        let hours = store.hours();
        assert_eq!(hours[0].counts.dropped, 1);
    }

    #[test]
    fn a_delivered_notification_expiring_is_no_drop() {
        let mut store = store();
        let id = store
            .add(alice(), note("one", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();
        let entry = store.take(1).pop().unwrap();
        store.settle(&entry);
        assert!(store.mark_received(id, 0));

        store.sweep(HOUR);

        assert!(store.hours().iter().all(|hour| hour.counts.dropped == 0));
    }

    #[test]
    fn a_funnel_counts_an_ask_that_never_became_a_notification() {
        // What `send` does for an app it cannot send for: the ask is counted, and
        // so is the loss, both in the funnel the app named.
        let mut store = store();
        let funnel = store.funnel_id("promo");
        store.record(0, Event::Queued, 1);
        store.record_in_funnel(funnel, Event::Queued, 1);
        store.record(0, Event::Dropped, 1);
        store.record_in_funnel(funnel, Event::Dropped, 1);

        let funnels = store.funnels();
        assert_eq!(
            (funnels[0].counts.queued, funnels[0].counts.dropped),
            (1, 1)
        );
        assert_eq!(store.hours()[0].counts.queued, 1);
    }

    #[test]
    fn an_open_counts_once_and_only_while_the_window_is_open() {
        let mut store = store();
        let id = store
            .add(alice(), note("one", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();
        let entry = store.take(1).pop().unwrap();
        store.settle(&entry);

        assert!(store.mark_opened(id, 0), "somebody acted on it");
        assert!(!store.mark_opened(id, 0), "and cannot act on it twice");
        assert_eq!(store.hours()[0].counts.opened, 1);

        store.sweep(HOUR);
        assert!(!store.mark_opened(id, 0), "its window has closed");
        assert_eq!(store.hours()[0].counts.opened, 1);
    }

    #[test]
    fn a_labelled_notification_counts_in_its_funnel_and_its_hour() {
        let mut store = store();
        let mut labelled = note("one", Some("k"), None);
        labelled.funnel = Some("promo".into());
        store.add(alice(), labelled, HOUR, ROOMY, 0);
        let entry = store.take(1).pop().unwrap();
        store.record_for(&entry, Event::Accepted, 1);

        let funnels = store.funnels();
        assert_eq!(funnels.len(), 1);
        assert_eq!(funnels[0].name, "promo");
        assert_eq!(funnels[0].counts.accepted, 1);
        assert_eq!(store.hours()[0].counts.accepted, 1, "and in its hour");
    }

    #[test]
    fn a_forgotten_funnel_takes_its_counts_and_is_not_reopened() {
        let mut store = store();
        let mut labelled = note("one", Some("k"), None);
        labelled.funnel = Some("promo".into());
        store.add(alice(), labelled, HOUR, ROOMY, 0);
        let entry = store.take(1).pop().unwrap();

        store.forget_funnel("promo");
        store.record_for(&entry, Event::Accepted, 1);

        assert!(store.funnels().is_empty());
        assert_eq!(store.hours()[0].counts.accepted, 1, "its hour still counts");
    }

    #[test]
    fn a_dismissed_notification_internet_identity_took_stays_readable_as_dismissed() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();
        let batch = store.take(10);
        store.settle(&batch[0]);

        store.dismiss(alice(), "k");

        assert!(store.holds(id), "a device woken for it still pulls it");
        assert!(store.content_of(id, 0).unwrap().dismissed);
        store.sweep(HOUR);
        assert!(!store.holds(id), "gone once it expires");
    }

    #[test]
    fn a_notification_dismissed_while_out_with_a_batch_is_accepted_as_dismissed() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();
        let batch = store.take(10);

        store.dismiss(alice(), "k");
        store.settle(&batch[0]);

        assert!(store.content_of(id, 0).unwrap().dismissed);
    }

    #[test]
    fn a_dismissed_retry_found_past_its_expiry_is_no_drop() {
        let mut store = store();
        store.add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0);
        let first = store.take(10)[0];
        store.park(first, 0);
        store.promote(HOUR);
        let retry = store.take(10);
        store.dismiss(alice(), "k");

        let (live, expired) = store.sendable(retry, HOUR);

        assert!(live.is_empty());
        assert_eq!(expired, 0);
        assert_eq!(dropped(&store), 0);
    }

    #[test]
    fn a_dismissed_notification_internet_identity_took_expiring_is_no_drop() {
        let mut store = store();
        store.add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0);
        let batch = store.take(10);
        store.settle(&batch[0]);
        store.dismiss(alice(), "k");

        store.sweep(HOUR);

        assert_eq!(dropped(&store), 0);
    }

    #[test]
    fn a_notification_dismissed_during_its_second_attempt_is_no_drop() {
        let mut store = store();
        store.add(alice(), note("x", Some("k"), None), 30 * HOUR, ROOMY, 0);
        let first = store.take(10)[0];
        store.park(first, 0);
        store.promote(30 * HOUR - 1);
        let second = store.take(10)[0];

        store.dismiss(alice(), "k");
        store.park(second, 30 * HOUR - 1);

        assert_eq!(store.backlog(), 0, "not tried again");
        assert_eq!(dropped(&store), 0);
    }

    #[test]
    fn a_receipt_and_a_dismissal_during_the_second_attempt_count_it_out_once() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), 30 * HOUR, ROOMY, 0)
            .unwrap();
        let first = store.take(10).pop().unwrap();
        store.park(first, 0);
        store.promote(30 * HOUR - 1);
        let second = store.take(10).pop().unwrap();
        store.add(
            alice(),
            note("other", Some("o"), None),
            30 * HOUR,
            ROOMY,
            30 * HOUR - 1,
        );

        assert!(store.mark_received(id, 0));
        store.dismiss(alice(), "k");
        store.park(second, 30 * HOUR - 1);

        assert_eq!(store.backlog(), 1, "only the other one is still to send");
        assert!(!store.holds(id), "refused and dismissed, so deleted");
        assert_eq!(dropped(&store), 0);
        assert_eq!(accepted(&store), 0);
    }

    #[test]
    fn a_resend_of_a_waiting_notification_updates_it_in_place() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();

        store.add(alice(), note("y", Some("k"), None), 2 * HOUR, ROOMY, MINUTE);

        assert_eq!(store.backlog(), 1, "one send, not two");
        let batch = store.take(10);
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].expires_at, 2 * HOUR, "the later window");
        assert_eq!(batch[0].queued_hour, 0, "the same entry");
        assert_eq!(store.content_of(id, 0).unwrap().title, "y");
    }

    #[test]
    fn a_resend_of_a_parked_notification_keeps_its_retry_state() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();
        let first = store.take(10)[0];
        store.park(first, 0);

        store.add(alice(), note("y", Some("k"), None), HOUR, ROOMY, MINUTE);

        store.promote(HOUR - 1);
        let second = store.take(10);
        assert!(second[0].retried, "the second attempt is still its last");
        assert_eq!(store.content_of(id, 0).unwrap().title, "y");
        store.park(second[0], HOUR - 1);
        assert!(!store.holds(id), "so a second refusal drops it");
    }

    #[test]
    fn a_resend_during_a_send_is_a_new_send_the_earlier_answer_does_not_settle() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();
        let earlier = store.take(10);
        store.mark_received(id, 0);

        store.add(
            alice(),
            note("y", Some("k"), None),
            2 * HOUR,
            ROOMY,
            HOUR / 2,
        );
        store.settle(&earlier[0]);

        assert_eq!(store.backlog(), 1, "the resend still waits to be sent");
        let resend = store.take(10);
        assert_eq!(resend.len(), 1);
        assert!(!resend[0].received, "with state of its own");
        assert!(!resend[0].retried);
        assert_eq!(resend[0].expires_at, 2 * HOUR);
    }

    #[test]
    fn a_resend_after_internet_identity_took_it_is_a_new_send() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), 3 * HOUR, ROOMY, 0)
            .unwrap();
        let batch = store.take(10);
        store.settle(&batch[0]);
        store.mark_received(id, 0);

        // The original has not expired yet, so this replaces a live one.
        store.add(
            alice(),
            note("y", Some("k"), None),
            4 * HOUR,
            ROOMY,
            2 * HOUR,
        );

        let resend = store.take(10);
        assert_eq!(resend.len(), 1);
        assert!(!resend[0].received, "with state of its own");
        assert_eq!(resend[0].queued_hour, 2, "in the hour it was sent again");
    }

    #[test]
    fn sending_again_after_a_dismissal_is_a_live_notification() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();
        let batch = store.take(10);
        store.settle(&batch[0]);
        store.dismiss(alice(), "k");

        store.add(alice(), note("y", Some("k"), None), HOUR, ROOMY, 0);

        assert!(!store.content_of(id, 0).unwrap().dismissed);
    }

    #[test]
    fn evicting_an_accepted_notification_no_channel_showed_counts_a_drop() {
        let mut store = store();
        let capacity = 132;
        let unseen = store
            .add(alice(), sized("unseen", 66), HOUR, capacity, 0)
            .unwrap();
        let batch = store.take(10).pop().unwrap();
        store.record_for(&batch, Event::Accepted, 1);
        store.settle(&batch);
        store.dismiss(alice(), "unseen");
        let shown = store
            .add(alice(), sized("shown", 66), 2 * HOUR, capacity, 0)
            .unwrap();
        let batch = store.take(10).pop().unwrap();
        store.settle(&batch);
        assert!(store.mark_received(shown, 0));

        store
            .add(alice(), sized("new", 66), 3 * HOUR, capacity, HOUR / 2)
            .expect("room is made for it");
        assert!(!store.holds(unseen), "the soonest to expire goes first");
        assert_eq!(dropped(&store), 1, "dismissed or not, nothing showed it");
        let batch = store.take(10).pop().unwrap();
        store.settle(&batch);

        store
            .add(alice(), sized("newer", 66), HOUR, capacity, HOUR / 2)
            .expect("room is made for it");
        assert!(!store.holds(shown));
        assert_eq!(dropped(&store), 1, "a channel showed this one");
    }

    #[test]
    fn evicting_a_waiting_notification_counts_a_drop_in_its_own_hour() {
        let mut store = store();
        let capacity = 132;
        store.add(alice(), sized("old", 66), HOUR, capacity, 0);
        store.add(alice(), sized("older", 66), HOUR, capacity, 0);

        store
            .add(alice(), sized("new", 66), 3 * HOUR, capacity, 2 * HOUR - 1)
            .expect("room is made for it");

        let hours = store.hours();
        assert_eq!(hours.len(), 2);
        assert_eq!(hours[0].start, 0, "the drop where it came in");
        assert_eq!(hours[0].counts.dropped, 1);
        assert_eq!(hours[1].start, HOUR, "the error where it happened");
        assert_eq!(hours[1].errors, vec![(ErrorKind::Evicted, 1)]);
        assert_eq!(hours[1].counts.dropped, 0);
    }

    #[test]
    fn planning_room_reads_the_size_from_the_entry() {
        let mut store = store();
        let id = store.add(alice(), sized("k", 90), HOUR, ROOMY, 0).unwrap();
        store.add(alice(), sized("k", 70), HOUR, ROOMY, 0);

        assert_eq!(store.entry_of(id).map(|(_, entry)| entry.size), Some(70));
        assert_eq!(store.stored_content_bytes(), 70);
    }

    fn errors_in(store: &Store, kind: ErrorKind) -> u64 {
        store
            .hours()
            .iter()
            .flat_map(|bucket| bucket.errors.iter())
            .filter(|(seen, _)| *seen == kind)
            .map(|(_, count)| count)
            .sum()
    }

    fn titled(value: &str) -> Occurrence {
        Occurrence {
            field: Some("title".into()),
            value: Some(value.into()),
            detail: "cut".into(),
            ..Occurrence::default()
        }
    }

    #[test]
    fn an_error_row_round_trips() {
        row_round_trip(MetricsRow::Error(ErrorSeen {
            kind: ErrorKind::NoChannel,
            field: None,
            value: Some("v".into()),
            recipient: Some(alice()),
            key: Some("k".into()),
            detail: "refused".into(),
            first_at: 1,
            last_at: 2,
            count: 3,
        }));
        row_round_trip(MetricsRow::Error(ErrorSeen {
            kind: ErrorKind::OriginUnset,
            field: None,
            value: None,
            recipient: None,
            key: None,
            detail: String::new(),
            first_at: 0,
            last_at: 0,
            count: 1,
        }));
    }

    #[test]
    fn an_error_counts_in_the_hour_it_happens_and_an_exact_repeat_merges() {
        let mut store = store();
        store.record_error(HOUR + 1, ErrorKind::TitleTooLong, titled("a"));
        store.record_error(2 * HOUR, ErrorKind::TitleTooLong, titled("b"));
        store.record_error(2 * HOUR + 5, ErrorKind::TitleTooLong, titled("a"));

        let hours = store.hours();
        assert_eq!(hours.len(), 2);
        assert_eq!(hours[0].errors, vec![(ErrorKind::TitleTooLong, 1)]);
        assert_eq!(hours[1].errors, vec![(ErrorKind::TitleTooLong, 2)]);

        let recent = store.recent_errors();
        assert_eq!(recent.len(), 2, "two values, two entries");
        assert_eq!(
            recent[0].value.as_deref(),
            Some("a"),
            "the repeat is newest"
        );
        assert_eq!(
            (recent[0].first_at, recent[0].last_at, recent[0].count),
            (HOUR + 1, 2 * HOUR + 5, 2)
        );
        assert_eq!(recent[1].value.as_deref(), Some("b"));
    }

    #[test]
    fn the_same_value_of_another_kind_is_another_entry() {
        let mut store = store();
        store.record_error(0, ErrorKind::TitleTooLong, titled("a"));
        store.record_error(0, ErrorKind::TitleCharacters, titled("a"));

        assert_eq!(store.recent_errors().len(), 2);
    }

    #[test]
    fn the_recent_errors_are_the_last_fifty_newest_first() {
        let mut store = store();
        for i in 0..60 {
            store.record_error(i, ErrorKind::BodyTooLong, titled(&i.to_string()));
        }

        let recent = store.recent_errors();
        assert_eq!(recent.len(), KEEP_ERRORS);
        assert_eq!(recent[0].value.as_deref(), Some("59"));
        assert_eq!(recent[KEEP_ERRORS - 1].value.as_deref(), Some("10"));
        assert_eq!(errors_in(&store, ErrorKind::BodyTooLong), 60, "all counted");
    }

    #[test]
    fn an_error_keeps_256_characters_of_what_it_was_given() {
        let mut store = store();
        store.record_error(
            0,
            ErrorKind::BodyTooLong,
            Occurrence {
                value: Some("é".repeat(1_000)),
                key: Some("k".repeat(1_000)),
                detail: "d".repeat(1_000),
                ..Occurrence::default()
            },
        );

        let seen = store.recent_errors().pop().unwrap();
        assert_eq!(seen.value.map(|value| value.chars().count()), Some(256));
        assert_eq!(seen.key.map(|key| key.len()), Some(256));
        assert_eq!(seen.detail.len(), 256);
    }

    #[test]
    fn at_most_a_hundred_reports_wait() {
        let mut store = store();
        for i in 0..150 {
            store.record_error(0, ErrorKind::CallFailed, titled(&i.to_string()));
        }

        let reports = store.take_reports();
        assert_eq!(reports.len(), KEEP_REPORTS);
        assert_eq!(reports[0].value.as_deref(), Some("0"), "the first ones");
        assert!(!store.has_reports());
    }

    #[test]
    fn every_loss_names_its_kind() {
        let mut store = store();
        let capacity = 132;

        store.add(alice(), sized("unsent", 66), HOUR, capacity, 0);
        let batch = store.take(10);
        store.sendable(batch, HOUR);
        assert_eq!(errors_in(&store, ErrorKind::ExpiredUnsent), 1);

        store.add(alice(), sized("late", 66), 3 * HOUR, capacity, 2 * HOUR);
        let entry = store.take(10).pop().unwrap();
        store.defer(entry, 3 * HOUR, 2 * HOUR);
        assert_eq!(errors_in(&store, ErrorKind::ExpiredUnsent), 2);

        store.add(alice(), sized("unseen", 66), 4 * HOUR, capacity, 3 * HOUR);
        let entry = store.take(10).pop().unwrap();
        store.settle(&entry);
        store.sweep(4 * HOUR);
        assert_eq!(errors_in(&store, ErrorKind::ExpiredUnseen), 1);

        store.add(alice(), sized("a", 66), 6 * HOUR, capacity, 5 * HOUR);
        store.add(alice(), sized("b", 66), 6 * HOUR, capacity, 5 * HOUR);
        store.add(alice(), sized("c", 66), 6 * HOUR, capacity, 5 * HOUR);
        assert_eq!(errors_in(&store, ErrorKind::Evicted), 1);

        let recent = store.recent_errors();
        assert_eq!(recent[0].kind, ErrorKind::Evicted);
        assert_eq!(recent[0].recipient, Some(alice()));
        assert_eq!(dropped(&store), 4);
    }

    #[test]
    fn a_dismissed_resend_of_a_key_internet_identity_has_keeps_its_content_until_it_expires() {
        for earlier in ["accepted", "in flight"] {
            let mut store = store();
            let id = store
                .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
                .unwrap();
            let batch = store.take(10).pop().unwrap();
            if earlier == "accepted" {
                store.settle(&batch);
            }

            store.add(alice(), note("y", Some("k"), None), 2 * HOUR, ROOMY, MINUTE);
            store.dismiss(alice(), "k");

            let content = store.content_of(id, MINUTE);
            assert_eq!(
                content.as_ref().map(|content| content.title.as_str()),
                Some("y"),
                "{earlier}: a device woken for the first send still pulls it"
            );
            assert!(content.unwrap().dismissed, "{earlier}");
            assert_eq!(store.backlog(), 0, "{earlier}: never sent");
            assert!(store.take(10).is_empty(), "{earlier}");
            store.sweep(2 * HOUR);
            assert!(!store.holds(id), "{earlier}: gone once it expires");
            assert_eq!(dropped(&store), 0, "{earlier}");
        }
    }

    #[test]
    fn a_dismissed_resend_refused_after_an_earlier_delivery_keeps_its_content() {
        let mut store = store();
        let id = store
            .add(alice(), note("x", Some("k"), None), HOUR, ROOMY, 0)
            .unwrap();
        let batch = store.take(10).pop().unwrap();
        store.settle(&batch);
        store.add(alice(), note("y", Some("k"), None), 2 * HOUR, ROOMY, MINUTE);
        let resend = store.take(10).pop().unwrap();

        store.dismiss(alice(), "k");
        store.park(resend, MINUTE);

        assert!(store.content_of(id, MINUTE).unwrap().dismissed);
        assert_eq!(store.backlog(), 0);
    }

    #[test]
    fn the_next_expiry_is_the_soonest_accepted_one_alone() {
        let mut store = store();
        store.add(alice(), note("x", Some("waiting"), None), HOUR, ROOMY, 0);
        assert_eq!(store.next_expiry(), None, "nothing accepted");

        store.add(alice(), note("x", Some("late"), None), 3 * HOUR, ROOMY, 0);
        store.add(alice(), note("x", Some("soon"), None), 2 * HOUR, ROOMY, 0);
        for entry in store.take(10) {
            if entry.expires_at > HOUR {
                store.settle(&entry);
            } else {
                store.requeue(entry, 0);
            }
        }

        assert_eq!(store.next_expiry(), Some(2 * HOUR));
        assert_eq!(store.next_due(), Some(0), "the waiting one is due now");
    }
}
