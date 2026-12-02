//! The smallest app that sends through the Rust library: what the end-to-end
//! tests call, and nothing else. `../app.did` is its interface, shared with
//! the Motoko app.

use candid::{CandidType, Principal};
use ic_cdk::{init, post_upgrade, query, update};
use ic_stable_structures::memory_manager::{MemoryId, MemoryManager};
use ic_stable_structures::DefaultMemoryImpl;
use identity_notifications as notifications;
use notifications::{Memories, Misconfigured, Notification};
use std::cell::RefCell;
use std::time::Duration;

notifications::endpoints!();

thread_local! {
    static MEMORIES: RefCell<MemoryManager<DefaultMemoryImpl>> =
        RefCell::new(MemoryManager::init(DefaultMemoryImpl::default()));
}

#[derive(CandidType)]
struct Status {
    backlog: u64,
    misconfigured: Option<String>,
}

#[init]
fn init() {
    open_notifications();
}

#[post_upgrade]
fn post_upgrade() {
    open_notifications();
}

fn open_notifications() {
    MEMORIES.with_borrow(|manager| {
        notifications::init(
            manager,
            Memories {
                entries: MemoryId::new(0),
                content: MemoryId::new(1),
                metrics: MemoryId::new(2),
                state: MemoryId::new(3),
            },
            None,
        )
    });
}

#[update]
fn send(to: Principal, key: String, title: String, body: Option<String>) {
    notifications::send(
        to,
        Notification {
            title,
            body,
            url: Some("/inbox".into()),
            key: Some(key),
            ..Default::default()
        },
    );
}

#[update]
fn send_held(to: Principal, key: String, title: String, delay_seconds: u64) {
    notifications::send(
        to,
        Notification {
            title,
            url: Some("/inbox".into()),
            key: Some(key),
            delay: Some(Duration::from_secs(delay_seconds)),
            ..Default::default()
        },
    );
}

#[update]
fn dismiss(to: Principal, key: String) {
    notifications::dismiss(to, &key);
}

#[query]
fn status() -> Status {
    let metrics = notifications::metrics();
    Status {
        backlog: metrics.backlog,
        misconfigured: metrics.misconfigured.map(|since| {
            match since.why {
                Misconfigured::Origin => "origin",
                Misconfigured::Sender => "sender",
                Misconfigured::NotAuthorizedSender => "not_authorized_sender",
                Misconfigured::NotListedFrontend => "not_listed_frontend",
            }
            .to_string()
        }),
    }
}
