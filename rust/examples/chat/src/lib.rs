//! A chat canister, to show what using the library looks like from outside:
//! one-to-one conversations and groups, and three calls into the library.

use candid::{CandidType, Principal};
use ic_cdk::api::{msg_caller, time};
use ic_cdk::{init, post_upgrade, query, update};
use ic_stable_structures::memory_manager::{MemoryId, MemoryManager, VirtualMemory};
use ic_stable_structures::storable::Bound;
use ic_stable_structures::{DefaultMemoryImpl, StableBTreeMap, Storable};
use identity_notifications as notifications;
use identity_notifications::{Memories, Metrics, Notification};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cell::RefCell;

type Memory = VirtualMemory<DefaultMemoryImpl>;

/// This app's own memories. The library's are named where it is handed them,
/// below.
const CHATS_MEMORY: MemoryId = MemoryId::new(0);
const READ_MEMORY: MemoryId = MemoryId::new(1);
const LOOKED_AT_MEMORY: MemoryId = MemoryId::new(2);

/// Someone whose page reported this conversation this recently is looking at
/// it, so a new message there needs no notification; other conversations still
/// notify them. It covers the 5 second report interval, the time an update call
/// takes to land, and one late or missed report.
const LOOKING_WINDOW_NANOS: u64 = 10_000_000_000;

// The two endpoints Internet Identity calls. Nothing else to wire up.
notifications::endpoints!();

#[derive(Clone, CandidType, Serialize, Deserialize)]
struct Message {
    from: Principal,
    text: String,
    at: u64,
}

#[derive(Clone, Default, CandidType, Serialize, Deserialize)]
struct Conversation {
    members: Vec<Principal>,
    messages: Vec<Message>,
}

impl Storable for Conversation {
    const BOUND: Bound = Bound::Unbounded;

    fn to_bytes(&self) -> Cow<'_, [u8]> {
        Cow::Owned(candid::encode_one(self).expect("candid encoding"))
    }

    fn into_bytes(self) -> Vec<u8> {
        candid::encode_one(&self).expect("candid encoding")
    }

    fn from_bytes(bytes: Cow<[u8]>) -> Self {
        candid::decode_one(bytes.as_ref()).expect("candid decoding")
    }
}

thread_local! {
    static MEMORIES: RefCell<MemoryManager<DefaultMemoryImpl>> =
        RefCell::new(MemoryManager::init(DefaultMemoryImpl::default()));

    static CHATS: RefCell<StableBTreeMap<String, Conversation, Memory>> = RefCell::new(
        StableBTreeMap::init(MEMORIES.with_borrow(|manager| manager.get(CHATS_MEMORY))),
    );

    static READ: RefCell<StableBTreeMap<String, u64, Memory>> = RefCell::new(
        StableBTreeMap::init(MEMORIES.with_borrow(|manager| manager.get(READ_MEMORY))),
    );

    static LOOKED_AT: RefCell<StableBTreeMap<String, u64, Memory>> = RefCell::new(
        StableBTreeMap::init(MEMORIES.with_borrow(|manager| manager.get(LOOKED_AT_MEMORY))),
    );
}

/// One-to-one conversations are named by their two members, so both sides
/// arrive at the same one.
fn direct_id(a: Principal, b: Principal) -> String {
    let (first, second) = if a < b { (a, b) } else { (b, a) };
    format!("{first}|{second}")
}

#[update]
fn create_group(name: String, members: Vec<Principal>) -> String {
    let id = format!("group:{name}");
    let caller = msg_caller();
    let mut members = members;
    if !members.contains(&caller) {
        members.push(caller);
    }

    CHATS.with_borrow_mut(|chats| {
        chats.insert(
            id.clone(),
            Conversation {
                members,
                messages: Vec::new(),
            },
        )
    });
    id
}

#[update]
fn send_direct(to: Principal, text: String) {
    let caller = msg_caller();
    let id = direct_id(caller, to);

    CHATS.with_borrow_mut(|chats| {
        if !chats.contains_key(&id) {
            chats.insert(
                id.clone(),
                Conversation {
                    members: vec![caller, to],
                    messages: Vec::new(),
                },
            );
        }
    });

    post(&id, caller, text);
}

#[update]
fn send_to_group(id: String, text: String) {
    post(&id, msg_caller(), text);
}

/// Everyone in the conversation except the sender hears about it, unless they
/// are reading it right now.
fn post(id: &str, from: Principal, text: String) {
    let members = CHATS.with_borrow_mut(|chats| {
        let Some(mut conversation) = chats.get(&id.to_string()) else {
            return Vec::new();
        };
        conversation.messages.push(Message {
            from,
            text: text.clone(),
            at: time(),
        });
        let members = conversation.members.clone();
        chats.insert(id.to_string(), conversation);
        members
    });

    let now = time();
    let is_looking = |member: &Principal| {
        LOOKED_AT
            .with_borrow(|looked_at| looked_at.get(&format!("{member}|{id}")))
            .is_some_and(|at| now.saturating_sub(at) < LOOKING_WINDOW_NANOS)
    };

    for member in members
        .into_iter()
        .filter(|member| *member != from && !is_looking(member))
    {
        notifications::send(
            member,
            Notification {
                title: title(id, from),
                body: Some(text.clone()),
                url: Some(format!("https://chat.example.com/c/{id}")),
                // Names what this is about, so the next message updates this
                // notification rather than stacking another beside it.
                key: Some(id.to_string()),
                ..Default::default()
            },
        );
    }
}

/// Read state is a marker: it moves forward as they read and back when they
/// mark something unread again. The notification is stale only once nothing in
/// the conversation is unread.
#[update]
fn mark_read(id: String, up_to: u64) {
    let caller = msg_caller();
    READ.with_borrow_mut(|read| read.insert(format!("{caller}|{id}"), up_to));

    let newest = CHATS.with_borrow(|chats| {
        chats
            .get(&id)
            .and_then(|conversation| conversation.messages.last().map(|message| message.at))
    });

    if newest.is_some_and(|newest| up_to >= newest) {
        notifications::dismiss(caller, &id);
    }
}

/// The page calls this every 5 seconds while the conversation is open, the
/// page is visible and focused, and there was real input in the last 60
/// seconds, so the canister knows who is looking at which conversation. Focus
/// alone would let a page nobody sits at silence every other device.
#[update]
fn looking_at(id: String) {
    let caller = msg_caller();
    LOOKED_AT.with_borrow_mut(|looked_at| looked_at.insert(format!("{caller}|{id}"), time()));
}

#[query]
fn messages(id: String) -> Vec<Message> {
    CHATS.with_borrow(|chats| {
        chats
            .get(&id)
            .map(|conversation| conversation.messages)
            .unwrap_or_default()
    })
}

/// A month of hourly buckets in one reply — some 30KB, so a dashboard takes the
/// lot and slices it client-side.
#[query]
fn delivery_metrics() -> Metrics {
    notifications::metrics()
}

fn title(id: &str, from: Principal) -> String {
    if id.starts_with("group:") {
        format!("{id} · {from}")
    } else {
        from.to_string()
    }
}

#[init]
fn init() {
    open_notifications();
}

/// Nothing to save and nothing to restore: both this app's conversations and
/// the library's state are already in stable memory. All an upgrade needs is
/// the handle back.
#[post_upgrade]
fn post_upgrade() {
    open_notifications();
}

/// Which memory each part of the library gets: ids 10 to 13, clear of this
/// app's own.
fn open_notifications() {
    MEMORIES.with_borrow(|manager| {
        notifications::init(
            manager,
            Memories {
                entries: MemoryId::new(10),
                content: MemoryId::new(11),
                metrics: MemoryId::new(12),
                state: MemoryId::new(13),
                pauses: MemoryId::new(14),
            },
            None,
        )
    });
}

ic_cdk::export_candid!();

#[cfg(test)]
mod tests {
    /// Writes `chat.did` beside the crate, so the interface in the repo is the
    /// one the code exports rather than one somebody hand-edited.
    #[test]
    fn candid_is_up_to_date() {
        let exported = super::__export_service();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("chat.did");

        if std::env::var("BLESS").is_ok() {
            std::fs::write(&path, &exported).expect("writing chat.did");
        }

        let committed = std::fs::read_to_string(&path).expect("chat.did should exist");
        assert_eq!(
            committed.trim(),
            exported.trim(),
            "chat.did is stale — rerun with BLESS=1"
        );
    }
}
