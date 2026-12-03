# identity-notifications

Notify Internet Identity users from your canister. One call to send; the
library handles the ids, the batching, the retries, the content Internet
Identity pulls back, and the delivery metrics.

Motoko:

```motoko
notifications.send<system>(
  recipient,
  {
    title = "New message";
    body = ?text;
    url = ?("/chats/" # caller.toText());
    key = ?("chat-" # caller.toText());
    urgency = null;
    expiresIn = null;
    delay = null;
    funnel = null;
    metadata = null;
  },
);
```

Rust:

```rust
notifications::send(
    recipient,
    Notification {
        title: "New message".into(),
        body: Some(text),
        url: Some(format!("/chats/{from}")),
        key: Some(format!("chat-{from}")),
        ..Default::default()
    },
);
```

- **[motoko/](motoko/README.md)**: the Mops package, for a Motoko canister.
- **[rust/](rust/README.md)**: the crate, for a Rust canister.

Same surface, same behaviour. See [Releasing.md](Releasing.md) for how each is
released.

To see it working, sign in to the [notification
chat](https://oizmi-wyaaa-aaaam-ajo5q-cai.icp.net), a chat in channels that
notifies everyone in a channel of each message, with its own service worker
showing the notifications and taking replies. Its code is the Rust example,
[`rust/examples/chat`](rust/examples/chat).
