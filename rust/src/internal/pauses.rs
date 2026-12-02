//! Recipients Internet Identity refused, and until when a send to each is not
//! queued.
//!
//! One map holds two kinds of row: a pause per recipient, and an index row per
//! pause ordered by when it ends, so the pause that ends soonest is found
//! without a scan, for eviction once the map is full.

use super::store::Memory;
use candid::Principal;
use ic_stable_structures::storable::{Bound, Storable};
use ic_stable_structures::BTreeMap;
use minicbor::{Decode, Encode};
use std::borrow::Cow;

const MINUTE: u64 = 60_000_000_000;
const DAY: u64 = 24 * 60 * MINUTE;

/// How long the first refusal pauses a recipient.
pub const FIRST_PAUSE_NS: u64 = 10 * MINUTE;

/// How long a recipient has been refused before their pause doubles again: a
/// recipient refused for a month reaches [`LONGEST_PAUSE_NS`].
pub const PAUSE_DOUBLING_NS: u64 = 4 * DAY;

/// The longest a pause lasts.
pub const LONGEST_PAUSE_NS: u64 = DAY;

/// The most recipients paused at once. Past it, the pause that ends soonest
/// makes room.
pub const MAX_PAUSES: u64 = 1_000_000;

/// How long a refusal at `now` pauses a recipient first refused at
/// `first_refused_at`: [`FIRST_PAUSE_NS`], doubled for every
/// [`PAUSE_DOUBLING_NS`] since, and at most [`LONGEST_PAUSE_NS`].
pub fn pause_length(first_refused_at: u64, now: u64) -> u64 {
    let doublings = now.saturating_sub(first_refused_at) / PAUSE_DOUBLING_NS;
    u32::try_from(doublings)
        .ok()
        .and_then(|doublings| 1u64.checked_shl(doublings))
        .and_then(|factor| FIRST_PAUSE_NS.checked_mul(factor))
        .map_or(LONGEST_PAUSE_NS, |pause| pause.min(LONGEST_PAUSE_NS))
}

/// A paused recipient.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Pause {
    /// The first refusal since the recipient was last reached.
    #[n(0)]
    pub first_refused_at: u64,
    /// When a send to them is queued again, and tests whether they can be
    /// reached.
    #[n(1)]
    pub ends_at: u64,
}

/// A row's key: a recipient, or a pause's place in the order pauses end in.
/// Encoded as a tag byte, the end time big-endian for an index row, then the
/// principal's bytes, so the map orders index rows by when they end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PauseKey {
    Recipient(Principal),
    Ending(u64, Principal),
}

const RECIPIENT_TAG: u8 = 0;
const ENDING_TAG: u8 = 1;

impl Storable for PauseKey {
    const BOUND: Bound = Bound::Bounded {
        max_size: 1 + 8 + Principal::MAX_LENGTH_IN_BYTES as u32,
        is_fixed_size: false,
    };

    fn to_bytes(&self) -> Cow<'_, [u8]> {
        Cow::Owned(self.into_bytes())
    }

    fn into_bytes(self) -> Vec<u8> {
        match self {
            PauseKey::Recipient(recipient) => [&[RECIPIENT_TAG], recipient.as_slice()].concat(),
            PauseKey::Ending(ends_at, recipient) => [
                &[ENDING_TAG][..],
                &ends_at.to_be_bytes(),
                recipient.as_slice(),
            ]
            .concat(),
        }
    }

    fn from_bytes(bytes: Cow<[u8]>) -> Self {
        match bytes.split_first() {
            Some((&RECIPIENT_TAG, recipient)) => {
                PauseKey::Recipient(Principal::from_slice(recipient))
            }
            Some((&ENDING_TAG, rest)) => {
                let (ends_at, recipient) = rest.split_at(8);
                let ends_at = u64::from_be_bytes(
                    ends_at
                        .try_into()
                        .expect("an index row holds eight bytes of time"),
                );
                PauseKey::Ending(ends_at, Principal::from_slice(recipient))
            }
            _ => panic!("a pause key starts with a known tag"),
        }
    }
}

/// A recipient's pause, or the empty value of an index row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub enum PauseRow {
    #[n(0)]
    Pause(#[n(0)] Pause),
    #[n(1)]
    Ending,
}

impl Storable for PauseRow {
    const BOUND: Bound = Bound::Bounded {
        max_size: 32,
        is_fixed_size: false,
    };

    fn to_bytes(&self) -> Cow<'_, [u8]> {
        Cow::Owned(self.into_bytes())
    }

    fn into_bytes(self) -> Vec<u8> {
        minicbor::to_vec(self).expect("encoding into a vector does not fail")
    }

    fn from_bytes(bytes: Cow<[u8]>) -> Self {
        minicbor::decode(&bytes).expect("a pause row this version wrote decodes")
    }
}

pub struct Pauses {
    rows: BTreeMap<PauseKey, PauseRow, Memory>,
    /// [`MAX_PAUSES`], or fewer in a test.
    capacity: u64,
}

impl Pauses {
    pub fn new(rows: BTreeMap<PauseKey, PauseRow, Memory>, capacity: u64) -> Self {
        Self { rows, capacity }
    }

    /// The recipient's pause, ended or not.
    pub fn get(&self, recipient: Principal) -> Option<Pause> {
        match self.rows.get(&PauseKey::Recipient(recipient)) {
            Some(PauseRow::Pause(pause)) => Some(pause),
            _ => None,
        }
    }

    /// Whether a send to the recipient at `now` is not queued.
    pub fn is_paused(&self, recipient: Principal, now: u64) -> bool {
        self.get(recipient).is_some_and(|pause| now < pause.ends_at)
    }

    /// Internet Identity refused the recipient at `now`: paused for
    /// [`pause_length`] since their first refusal. A new recipient past
    /// [`MAX_PAUSES`] takes the place of the pause that ends soonest.
    pub fn refuse(&mut self, recipient: Principal, now: u64) {
        let previous = self.get(recipient);
        if previous.is_none() && self.num_pauses() >= self.capacity {
            self.evict_soonest();
        }
        let first_refused_at = previous.map_or(now, |pause| pause.first_refused_at);
        let pause = Pause {
            first_refused_at,
            ends_at: now.saturating_add(pause_length(first_refused_at, now)),
        };
        if let Some(previous) = previous {
            self.rows
                .remove(&PauseKey::Ending(previous.ends_at, recipient));
        }
        self.rows
            .insert(PauseKey::Recipient(recipient), PauseRow::Pause(pause));
        self.rows
            .insert(PauseKey::Ending(pause.ends_at, recipient), PauseRow::Ending);
    }

    /// The recipient was reached, or the app says they can be: no pause.
    pub fn resume(&mut self, recipient: Principal) {
        if let Some(PauseRow::Pause(pause)) = self.rows.remove(&PauseKey::Recipient(recipient)) {
            self.rows
                .remove(&PauseKey::Ending(pause.ends_at, recipient));
        }
    }

    /// How many recipients are paused, ended pauses included.
    pub fn num_pauses(&self) -> u64 {
        self.rows.len() / 2
    }

    fn evict_soonest(&mut self) {
        let soonest = self
            .rows
            .range(PauseKey::Ending(0, Principal::from_slice(&[]))..)
            .next()
            .map(|row| *row.key());
        if let Some(PauseKey::Ending(_, recipient)) = soonest {
            self.resume(recipient);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ic_stable_structures::memory_manager::{MemoryId, MemoryManager};
    use ic_stable_structures::DefaultMemoryImpl;

    const HOUR: u64 = 60 * MINUTE;

    fn pauses(capacity: u64) -> Pauses {
        let manager = Box::leak(Box::new(MemoryManager::init(DefaultMemoryImpl::default())));
        Pauses::new(BTreeMap::new(manager.get(MemoryId::new(0))), capacity)
    }

    fn user(n: u8) -> Principal {
        Principal::from_slice(&[n; 10])
    }

    #[test]
    fn a_refusal_pauses_and_a_later_one_grows_from_the_first() {
        let mut pauses = pauses(MAX_PAUSES);

        pauses.refuse(user(1), HOUR);
        assert!(pauses.is_paused(user(1), HOUR + FIRST_PAUSE_NS - 1));
        assert!(!pauses.is_paused(user(1), HOUR + FIRST_PAUSE_NS));
        assert!(!pauses.is_paused(user(2), HOUR), "nobody else");

        let later = HOUR + PAUSE_DOUBLING_NS;
        pauses.refuse(user(1), later);
        assert_eq!(
            pauses.get(user(1)),
            Some(Pause {
                first_refused_at: HOUR,
                ends_at: later + 2 * FIRST_PAUSE_NS,
            })
        );
        assert_eq!(pauses.num_pauses(), 1, "one pause per recipient");
    }

    #[test]
    fn resume_ends_a_pause_and_does_nothing_twice() {
        let mut pauses = pauses(MAX_PAUSES);
        pauses.refuse(user(1), HOUR);

        pauses.resume(user(1));
        pauses.resume(user(1));
        pauses.resume(user(2));

        assert!(!pauses.is_paused(user(1), HOUR));
        assert_eq!(pauses.num_pauses(), 0);

        pauses.refuse(user(1), 2 * HOUR);
        assert_eq!(
            pauses.get(user(1)).map(|pause| pause.first_refused_at),
            Some(2 * HOUR),
            "a resumed recipient starts over"
        );
    }

    #[test]
    fn a_full_map_makes_room_with_the_pause_that_ends_soonest() {
        let mut pauses = pauses(2);
        pauses.refuse(user(1), HOUR);
        pauses.refuse(user(2), 2 * HOUR);
        pauses.refuse(user(1), 3 * HOUR);

        pauses.refuse(user(3), 4 * HOUR);

        assert_eq!(pauses.num_pauses(), 2);
        assert_eq!(pauses.get(user(2)), None, "its pause ended first");
        assert!(pauses.get(user(1)).is_some());
        assert!(pauses.get(user(3)).is_some());
    }

    #[test]
    fn a_pause_doubles_every_four_days_up_to_a_day() {
        let lengths: Vec<u64> = (0..10)
            .map(|step| pause_length(0, step * PAUSE_DOUBLING_NS) / MINUTE)
            .collect();
        assert_eq!(
            lengths,
            vec![10, 20, 40, 80, 160, 320, 640, 1280, 1440, 1440]
        );
        assert_eq!(pause_length(0, PAUSE_DOUBLING_NS - 1), FIRST_PAUSE_NS);
        assert_eq!(pause_length(0, u64::MAX), LONGEST_PAUSE_NS);
        assert_eq!(
            pause_length(HOUR, 0),
            FIRST_PAUSE_NS,
            "a clock that went back"
        );
    }

    #[test]
    fn keys_round_trip_and_order_index_rows_by_their_end() {
        let alice = Principal::from_slice(&[1; 29]);
        let bob = Principal::anonymous();
        for key in [
            PauseKey::Recipient(alice),
            PauseKey::Recipient(bob),
            PauseKey::Ending(u64::MAX, alice),
            PauseKey::Ending(0, bob),
        ] {
            assert_eq!(PauseKey::from_bytes(key.to_bytes()), key);
            assert!(key.to_bytes().len() as u32 <= 38);
        }
        assert!(
            PauseKey::Ending(1, alice).to_bytes() < PauseKey::Ending(2, bob).to_bytes(),
            "the sooner end first"
        );
    }

    #[test]
    fn the_widest_row_fits_its_bound() {
        let row = PauseRow::Pause(Pause {
            first_refused_at: u64::MAX,
            ends_at: u64::MAX,
        });
        assert!(row.to_bytes().len() <= 32);
        assert_eq!(PauseRow::from_bytes(row.to_bytes()), row);
    }
}
