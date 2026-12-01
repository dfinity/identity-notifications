# identity-notifications

Notify Internet Identity users from a Motoko canister. One call to send; the
library handles ids, batching, retries, the content Internet Identity pulls
back, and the delivery metrics. For Rust, see
[identity-notifications on crates.io](https://crates.io/crates/identity-notifications).

## Using it

Requires moc 2.0.0 or later.

```motoko
import Notifications "mo:identity-notifications";
import NotificationState "mo:identity-notifications/State";
import Principal "mo:core/Principal";

actor {
  let notificationState = NotificationState.initState();
  include Notifications<system>(notificationState, null);

  public shared ({ caller }) func sendMessage(to : Principal, text : Text) : async () {
    // ... store the message ...

    notifications.send<system>(
      to,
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
    )
  };
};
```

The `url` opens the conversation and the `key` names it, so the next message
from that sender replaces the notification instead of stacking another beside
it.

`send` never refuses a notification for what is in it. Input that does not fit
is fixed and the notification goes out: a title is one line of at most 128
characters, a body at most 1024, a funnel at most 64, longer text is cut (the
system showing it adds its own ellipsis), and control characters and bidi
overrides are removed. A url is best given
as a path such as `/chats/7`: the library joins it to `notification_origin`
when a device pulls the content, so the app never needs its own origin. An
absolute `https://` url is kept, for another frontend of the same derivation
origin; any other scheme is dropped. `expiresIn` is how long the notification
is worth showing: an hour by default, from five minutes to a day. `delay` holds
it before it goes out, for at most an hour; sending again with the same key
never postpones one already waiting, and without a delay sends it now. Each field's rules are on
`Types.Notification`.

What was fixed, and everything that stops a notification afterwards, is a
`Types.ErrorKind` counted per hour in `metrics().hours`, and `recentErrors()`
returns the last 50 with the value that caused them. `metrics()` holds counts
and the funnel names the app chose, so an app can expose it publicly once
those names are fit to publish. `recentErrors()` holds user data, such
as the text of a message given as a title, so a method the app writes to expose
it is for its operators alone. To hear about each error as it happens,
pass a function as the mixin's second argument in place of `null`; it is called
from the library's own timer, never inside `send`.

`metadata` is data for the app's own service worker, delivered with the
notification's content and never shown by Internet Identity: whatever the
worker needs to render the notification its own way, such as an identifier to
look up an image by. It is an ICRC-3 map from text to `Types.Value` (blob, text, nat,
int, array or map). Everything in it counts toward the capacity ceiling, each
value and each map entry 8 bytes on top of what it holds.

Four more calls complete the surface:

```motoko
notifications.dismiss(recipient, "chat-" # sender.toText());  // no longer needed
notifications.resume(recipient);                 // they are back: queue sends to them again
notifications.metrics();                         // the pipeline, hour by hour
notifications.recentErrors();                    // the last errors, with user data
```

A recipient Internet Identity refuses, with no channel to wake or no account
at the app, is paused: that notification is dropped, and a send to them is
not queued and counted as `paused` in the metrics, and nowhere else. The
pause lasts ten minutes after the first refusal, doubles every four days the
recipient stays unreachable, and reaches a day after about a month. Once it
ends, the next send goes out and tests the recipient again. A notification
Internet Identity accepts ends the pause, and so does `resume(recipient)`, for an app
that knows the recipient is back, such as when they sign in.

Types come from their own module:

```motoko
import Types "mo:identity-notifications/Types";
```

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
| `notification_sender` | The Internet Identity canister to send through. | Every notification goes out through it, and only its pulls of the content are answered. Unset: every `send` is dropped and `metrics()` reports `#sender` under `misconfigured`. Another canister: the calls fail, and each notification is tried once more and dropped. |
| `notification_origin` | The frontend the notifications are for: the origin users open the app on. | Without a derivation origin it is also the application: Internet Identity reads its sender list there and looks for the recipients among its users. Unset: every `send` is dropped and `metrics()` reports `#origin`. Where its sender list does not name this canister, `metrics()` reports `#notAuthorizedSender` and the notifications wait in the outbox, tried again every minute until they expire. |
| `notification_derivation_origin` | Optional. The derivation origin `notification_origin` signs in with, where it is not its own. | The frontend's sign-in code picks it, as the `derivationOrigin` it passes to Internet Identity, so the canister cannot work it out and has to be told. Unset while the frontend signs in with one: Internet Identity reads the sender list and looks for the recipients at the frontend's origin instead. Where that list names this canister, the recipients have no account there: each is answered no such recipient, tried once more and dropped. |
| `notification_capacity_mb` | Optional. The most the outbox holds, in megabytes; 1024 by default. | The outbox is in this canister's own stable state, and holds each notification until Internet Identity takes it and its content until it expires. When a new one does not fit, others are shed to make room, waiting or set aside for another attempt alike: the least urgent first, and within that the soonest to expire. One that still does not fit is dropped. |

Set `notification_derivation_origin` only when the frontend signs in with a
`derivationOrigin`. Notifications then go to the users of that origin, which
must list this frontend in `/.well-known/ii-alternative-origins` and this
canister in its sender list. Until it does, `metrics()` reports
`#notListedFrontend` and the notifications wait in the outbox.

Internet Identity derives each user's principal from the origin the frontend
signs in with: its `derivationOrigin`, or its own origin where it passes none.
`notification_derivation_origin`, or `notification_origin` where no derivation
origin is set, names that origin, so it must match the frontend's sign-in code,
and the sign-in origin is not one to change. Moving sign-in to another
derivation origin gives every user a new principal, and what is queued for the
old ones is dropped. Switching between frontends of one derivation origin keeps
every principal, and what is queued goes out under the new frontend. The
Internet Identity specification describes this under [alternative frontend
origins](https://docs.internetcomputer.org/references/ii-spec#alternative-frontend-origins).

The app owns the library's state: `notificationState` is a stable field. An
app with an enhanced-migration chain declares it type-only,
`let notificationState : NotificationState.State;`, and gives it its value with
`NotificationState.initState()` in the migration that introduces it.

### Not notifying someone who is already looking

Decide in your canister before calling `send`. While a page is visible,
focused and in use (input in the last minute), it tells your canister what it
shows every 30 seconds, and at once when it opens a conversation or regains
focus. Send about that to a recipient whose last report is under 40 seconds
old with a `delay` of 30 seconds: the read call that records what they have
seen calls `dismiss`, which deletes the notification while it is held, so
their other devices are only notified of what they did not read in time. The
report only records the time.

These numbers suit a chat. The report interval trades update calls against
how soon the canister knows someone is looking, which is why opening a
conversation or regaining focus reports at once. The window is the interval
plus the time a call takes to land, with some slack; a longer one only means
more sends wait out the delay after someone leaves. The delay is how long
someone can look away before their other devices are notified, and must
exceed the time the page takes to show a message and record it read.
`expiresIn` counts from when the notification goes out, after the delay.

## Upgrades

The state the app declares is stable: the outbox, the content a channel may
still pull, the paused recipients, the hourly metrics and the learned batch
limit. The mixin keeps
none of its own, and arms its own flush again on the way back up, since no
Motoko timer survives an upgrade.

A release that changes `NotificationState.State` compatibly needs nothing from
the app. One that changes it incompatibly ships a frozen migration module in
this package, with the old and new types inline, and says which; the app calls
its `migrate` from one file of its own migration chain.

0.3 kept its state as stable fields of the actor. An app upgrading from it
drops them once with `(with migration = NotificationState.drop03)`, losing
what was queued and the metrics so far; the changelog has the steps.

## Development

```
mops install
mops test
```

`demo/chat` is a small chat canister with one-to-one and group conversations,
to show the calls. The full example is the Rust one, deployed as the
[notification chat](https://oizmi-wyaaa-aaaam-ajo5q-cai.icp.net) for anyone to
try: channels, presence, read positions and its own service worker, with the
same calls into the library as from Motoko. Its code is in
[`rust/examples/chat`](../rust/examples/chat).
