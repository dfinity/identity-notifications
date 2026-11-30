# identity-notifications

Notify Internet Identity users from a Rust canister. One call to send; the
library handles ids, batching, retries, the content Internet Identity pulls
back, and the delivery metrics. For Motoko, see
[identity-notifications on Mops](https://mops.one/identity-notifications).

## Using it

```toml
[dependencies]
identity-notifications = "0.1"
```

```rust
use candid::Principal;
use ic_cdk::api::msg_caller;
use ic_cdk::{init, post_upgrade, update};
use ic_stable_structures::memory_manager::{MemoryId, MemoryManager};
use ic_stable_structures::DefaultMemoryImpl;
use identity_notifications as notifications;
use identity_notifications::{Memories, Notification};
use std::cell::RefCell;

// The endpoints Internet Identity calls. Nothing else to wire up.
notifications::endpoints!();

thread_local! {
    static MEMORIES: RefCell<MemoryManager<DefaultMemoryImpl>> =
        RefCell::new(MemoryManager::init(DefaultMemoryImpl::default()));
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
                entries: MemoryId::new(10),
                content: MemoryId::new(11),
                metrics: MemoryId::new(12),
                state: MemoryId::new(13),
            },
        )
    });
}

#[update]
fn send_message(to: Principal, text: String) {
    let from = msg_caller();
    // ... store the message ...

    notifications::send(
        to,
        Notification {
            title: "New message".into(),
            body: text,
            url: Some(format!("https://chat.example.com/chats/{from}")),
            key: Some(format!("chat-{from}")),
            ..Default::default()
        },
    );
}
```

The `url` opens the conversation and the `key` names it, so the next message
from `from` replaces that notification instead of stacking another beside it.

`metadata` is data for the app's own service worker, delivered with the
notification's content and never shown by Internet Identity: whatever the
worker needs to render the notification its own way, such as an identifier to
look up an image by. It is an ICRC-3 map from text to [`Value`] (blob, text, nat,
int, array or map). Everything in it counts toward the capacity ceiling.

Two more calls complete the surface:

```rust
notifications::dismiss(recipient, &format!("chat-{from}")); // no longer needs attention
notifications::metrics();                        // the pipeline, hour by hour
```

Skip `send` to a recipient who is looking at what the notification is about
already: the thing its `key` names. Every 5 seconds the app's page reports what
it shows, but only while the page is visible and focused and there was real
input (pointer, key, touch or wheel) in the last 60 seconds. Focus alone is not
enough: a focused page nobody sits at would silence every other device. The
canister skips `send` about that thing to a recipient whose last report of it
executed within the last 10 seconds of canister time; notifications about
anything else still go out. Ten covers the 5 second interval, about 2 seconds
for an update call to land, and one late or missed report; anything shorter
makes a notification flash up whenever one report is slow. Deciding at send
time means the push never races the page's reports, because the canister
already sees them. Call `dismiss` in the same call that records what the person
has seen, so a notification seen later, or on another device, closes too.

Configuration is four environment variables, two of them optional:

```yaml
canisters:
  - name: backend
    settings:
      environment_variables:
        notification_sender:            "rdmx6-jaaaa-aaaaa-aaadq-cai"   # Internet Identity
        notification_origin:            "https://your-app.icp.net"
        notification_derivation_origin: "https://your-suite.icp.net"    # optional
        notification_capacity_mb:       "1024"                          # optional
```

| Variable | Meaning | Why it matters |
| --- | --- | --- |
| `notification_sender` | The Internet Identity canister to send through. | Every notification goes out through it, and only its pulls of the content are answered. Unset: every `send` is dropped and `metrics()` reports `Sender` under `misconfigured`. Another canister: the calls fail, and each notification is tried once more and dropped. |
| `notification_origin` | The frontend the notifications are for: the origin users open the app on. | Without a derivation origin it is also the application: Internet Identity reads its sender list there and looks for the recipients among its users. Unset: every `send` is dropped and `metrics()` reports `Origin`. Where its sender list does not name this canister, `metrics()` reports `NotAuthorizedSender` and the notifications wait in the outbox, tried again every minute until they expire. |
| `notification_derivation_origin` | Optional. The derivation origin `notification_origin` signs in with, where it is not its own. | The frontend's sign-in code picks it, as the `derivationOrigin` it passes to Internet Identity, so the canister cannot work it out and has to be told. Unset while the frontend signs in with one: Internet Identity reads the sender list and looks for the recipients at the frontend's origin instead. Where that list names this canister, the recipients have no account there: each is answered no such recipient, tried once more and dropped. |
| `notification_capacity_mb` | Optional. The most the outbox holds, in megabytes; 1024 by default. | The outbox is in this canister's own stable memory, in the memories given to `init`, and holds each notification until Internet Identity takes it and its content until it expires. When a new one does not fit, others are shed to make room, waiting or set aside for another attempt alike: the least urgent first, and within that the soonest to expire. One that still does not fit is dropped. |

Leave `notification_derivation_origin` unset when the frontend signs in as
itself. Set it when the frontend signs in with a `derivationOrigin`, such as one
frontend of a suite that shares the accounts of another origin: its users are
that application's users, so Internet Identity delivers to them there, and pulls
the content as them there. The application must list the frontend in its
`/.well-known/ii-alternative-origins`, and its sender list must name this
canister. Where it does not list the frontend, `metrics()` reports
`NotListedFrontend` under `misconfigured`, and the notifications wait in the
outbox until it does or they expire.

Set both once. Changing either changes every user's principal, and
notifications still queued then are dropped.

## Upgrades

Nothing to do beyond calling `init` again. The outbox, the content a channel
may still pull and the hourly metrics live in the stable memories you hand
over, so an upgrade neither serialises nor restores any of it, and `init` arms
a flush again if anything was still waiting, since timers do not survive an
upgrade either. The four memories are the library's alone: give it ids nothing
else in the canister uses.

## Development

```
cargo test
```

`examples/chat` is a chat canister with one-to-one and group conversations,
built as part of CI.
