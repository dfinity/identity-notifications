# Notification flow

How a notification travels from an app's canister to a user's device and back:
what each party calls, with what, and what it gets back. The library is the part
an app links into its canister. Internet Identity decides who receives a
notification and wakes their devices. A service worker on the device fetches the
content from the app and shows it.

A notification reaches the screen in one of two ways, and this document follows
both:

- **Through Internet Identity's service worker.** The default. Internet
  Identity's own worker fetches the content and shows it under the app's name.
- **Through the app's own service worker.** Where the app subscribed its own
  worker on a browser with `@icp-sdk/auth` (an installed web app, or a browser
  tab), that worker gets the wake-ups, fetches the content as the signed-in
  user, and shows it its own way.

The examples follow the notification chat at
https://oizmi-wyaaa-aaaam-ajo5q-cai.icp.net, whose code is the Rust example in
`rust/examples/chat`. Its worker draws the sender's avatar from the
notification's metadata, and replies inline from the notification.

## Parties

| Party | What it is |
| --- | --- |
| App canister | The app's backend, with this library linked in. It sends notifications and answers for their content. |
| Library | This package. It queues, batches and retries sends, stores the content until it expires, and serves it to the device that asks. |
| Internet Identity | The II canister. It checks that the app may send, finds the recipient's devices, and sends each one a wake-up. |
| App origin | The app's frontend origin. Its `/.well-known/ii-notification-senders` names the canisters that may send for it. |
| Push service | The browser vendor's Web Push endpoint that a device's subscription names. It only ever carries an encrypted wake-up. |
| II service worker | Internet Identity's worker on the device, for every browser where the app did not subscribe its own. |
| App service worker | The app's own worker, where the app subscribed it on this browser with `@icp-sdk/auth`: an installed web app, or a browser tab. |

## Reading the diagrams

The coloured bands say what travels in the calls inside them:

| Band | What travels |
| --- | --- |
| 🟦 Blue | Ids only: which notification, for whom. No text. |
| 🟩 Green | The content: title, body, url and metadata. Only ever between the app canister and a worker on the recipient's device. |
| 🟧 Orange | An encrypted wake-up through the push service. It names an inbox entry and nothing else. |
| 🟪 Purple | The user acting on the device. |

Solid arrows are calls, dashed arrows their replies, and open arrowheads
messages nobody waits on. Grey boxes group what runs on one machine.

## At a glance

```mermaid
sequenceDiagram
    box rgba(148,163,184,0.12) Internet Computer
        participant App as App canister<br/>with the library
        participant II as Internet Identity
    end
    participant Push as Push service
    box rgba(148,163,184,0.12) Recipient's device
        participant SW as Service worker
        actor User
    end

    rect rgba(59,130,246,0.14)
        App->>II: app_send_notification: ids and recipients
        II-->>App: which were not accepted, and why
    end
    rect rgba(249,115,22,0.16)
        II-)Push: encrypted wake-up naming an inbox entry
        Push-)SW: push event
    end
    rect rgba(59,130,246,0.14)
        SW->>II: which notification is this entry?
        II-->>SW: canister id and notification id
    end
    rect rgba(34,197,94,0.16)
        SW->>App: _internet_identity_notification_content(id)
        App-->>SW: title, body, url, metadata
    end
    SW->>User: notification
    rect rgba(168,85,247,0.14)
        User->>SW: click
    end
    rect rgba(59,130,246,0.14)
        SW->>App: _internet_identity_notification_opened(id)
    end
```

The content never travels through Internet Identity or the push service.

## 1. Sending

The app calls `send` and returns at once. The library stores the content,
collects sends for two seconds, and hands Internet Identity one batch of ids.
In the chat, Alice writes in a channel, and Bob is notified.

```mermaid
sequenceDiagram
    autonumber
    actor Alice as Alice's browser
    box rgba(148,163,184,0.12) Chat canister
        participant App as App code
        participant Lib as Library
    end
    participant II as Internet Identity
    participant Origin as App origin

    rect rgba(34,197,94,0.16)
        Alice->>App: send(text), as Alice
        App->>Lib: send(bob, Notification {<br/>title: "Alice in #35;main", body: text, url: "/", key,<br/>metadata: [("sender", Text(alice)), ("channel", ...)] })
        Lib->>Lib: id = hash(bob, key), or the next unkeyed id<br/>store the content under id, queue the id
    end
    Note over Lib: a timer flushes the queue two seconds later

    rect rgba(59,130,246,0.14)
        Lib->>II: app_send_notification({ origin, derivation_origin?,<br/>notifications: [{ id, recipient: bob, expires_at?, urgency? }] })
        II->>Origin: GET /.well-known/ii-notification-senders (cached)
        Origin-->>II: { senders: [chat canister] }

        alt the chat canister is not listed
            II-->>Lib: Err(NoSuchSender)
            Note over Lib: reported as misconfigured, the batch is tried again a minute later
        else the frontend is not listed by its derivation origin
            II-->>Lib: Err(NoSuchFrontend)
            Note over Lib: the same
        else the batch is larger than II takes
            II-->>Lib: Err(TooManyNotifications { limit })
            Note over Lib: sent again in batches of limit
        else the sender list is still being fetched
            II-->>Lib: Ok({ not_accepted: every one Deferred { retry_after } })
            Note over Lib: tried again at retry_after
        else listed
            II->>II: each into the recipient's backlog
            II-->>Lib: Ok({ not_accepted: [{ id, recipient, reason }] })
            Note over Lib: accepted: content kept until it expires<br/>NoSuchRecipient or NoChannel: one more attempt later in its window
        end
    end
```

What each side keeps:

- **The library** keeps a notification's content until it expires, so a device
  woken for it can still fetch it, unless the notification is dropped first:
  after its final refused attempt, when Internet Identity would only retry
  after it expires, or when the outbox needs the room (the least urgent and
  soonest to expire first, accepted ones last). A send under a `key` replaces the
  earlier one with that key. `dismiss` takes a notification back. The ones
  never sent are deleted, and a device woken for one already sent finds it
  marked `dismissed` and leaves it alone, whichever worker fetched it.
- **Internet Identity** keeps only which notification to deliver to which
  identity, never its text.

## 2. Waking the devices

Internet Identity works through its backlog on a timer, most urgent first. For
each of the recipient's browsers that allows the app to notify it, it puts an
entry in that browser's inbox and posts a wake-up to the push service the
browser subscribed with. Where the app subscribed its own worker on that
browser, the wake-up goes to the app's worker instead of Internet Identity's.

```mermaid
sequenceDiagram
    autonumber
    participant II as Internet Identity
    participant Push as Push service
    box rgba(148,163,184,0.12) Bob's device
        participant IISW as II service worker
        participant AppSW as App service worker
    end

    II->>II: take from the backlog, most urgent first
    II->>II: bob's principal for this origin, to his identity,<br/>to its browsers that allow the app
    loop each of those browsers
        II->>II: inbox entry { inbox_notification_id,<br/>canister_id, id, origin, account, expires_at }
        alt the app subscribed its own worker on this browser
            rect rgba(249,115,22,0.16)
                II-)Push: POST to the app's subscription<br/>VAPID, TTL, Urgency headers<br/>body: encrypted { inbox_notification_id }
                Push-)AppSW: push event
            end
        else
            rect rgba(249,115,22,0.16)
                II-)Push: POST to Internet Identity's subscription<br/>VAPID, TTL, Urgency headers<br/>body: encrypted { anchor_number, browser_id, inbox_notification_id }
                Push-)IISW: push event
            end
        end
    end
```

## 3. Showing it through Internet Identity's service worker

The worker turns the wake-up into a notification by fetching the content from
the app, with a delegation Internet Identity mints for that one purpose.

```mermaid
sequenceDiagram
    autonumber
    participant Push as Push service
    box rgba(148,163,184,0.12) Bob's device
        participant SW as II service worker
        actor User as Bob
    end
    participant II as Internet Identity
    participant App as Chat canister<br/>with the library

    rect rgba(249,115,22,0.16)
        Push-)SW: push { anchor_number, browser_id, inbox_notification_id }
    end
    Note over SW: reads what is on screen once, before showing anything
    par its own notification, first
        rect rgba(59,130,246,0.14)
            SW->>II: browser_get_notification({ anchor_number,<br/>browser_id, inbox_notification_id }), signed by the browser
            II-->>SW: Ok({ notification: [{ origin, account_number, canister_id, id }] })
        end
        opt no pull delegation held for this origin and account
            rect rgba(59,130,246,0.14)
                SW->>II: prepare_notification_delegation({ anchor_number,<br/>origin, account_number, session_key })
                II-->>SW: Ok({ user_key, expiration, sender_info })
                SW->>II: get_notification_delegation({ anchor_number,<br/>origin, account_number, session_key, expiration })
                II-->>SW: Ok({ signed_delegation, sender_info_signature })
            end
            Note over SW: the mint is raced against eight seconds. Only past that,<br/>a placeholder shows, replaced in this same wake-up once the mint lands
        end
        rect rgba(34,197,94,0.16)
            SW->>App: _internet_identity_notification_content(id)<br/>with sender_info and its signature
            App->>App: II signed it, for the app's derivation origin,<br/>or its frontend origin where none is set,<br/>and its account is the recipient
            App-->>SW: { title, body, url, metadata, dismissed },<br/>or null once it expired
        end
    and the other app notifications on screen: four calls at a time, for two seconds
        loop each, with its own delegation
            rect rgba(34,197,94,0.16)
                SW->>App: _internet_identity_notification_content(its id)
                App-->>SW: { ..., dismissed } or null
            end
        end
    end
    Note over SW: decided as soon as its own notification is in,<br/>with the other answers in by then
    SW->>User: close the other copies the app answered dismissed or expired
    alt live
        SW->>User: "Notification chat · Alice in #35;main", body, the app's icon, under its tag,<br/>replacing a copy in place (Apple's WebKit: closes it first)
    else dismissed
        SW->>User: close its copy, show nothing<br/>(Apple's WebKit: shown again, silently, under its tag)
    else expired
        SW->>User: close its copy, show nothing<br/>(Apple's WebKit: the placeholder)
    end
    Note over SW,App: an answer about another copy that arrives later still closes it
    par
        rect rgba(59,130,246,0.14)
            SW->>App: _internet_identity_notification_received(id), if shown
        end
    and
        rect rgba(59,130,246,0.14)
            SW->>II: browser_remove_notification({ anchor_number,<br/>browser_id, inbox_notification_id, not_shown? })
        end
    end

    rect rgba(168,85,247,0.14)
        User->>SW: notificationclick
    end
    SW->>User: open the url, where the app's origin serves it, or the app
    rect rgba(59,130,246,0.14)
        SW->>App: _internet_identity_notification_opened(id), same delegation
    end
```

Notes:

- The pull delegation can read the account's notifications from this app and
  report them received and opened, and nothing else. Its principal is
  derived from the account's seed but is not the account's principal. The app
  reads the account from `sender_info`, which the IC checks against its
  signature before the call runs. The caller principal carries no authority.
- The app compares that origin in Internet Identity's spelling, which writes
  `icp0.io` and `icp.net` gateway origins as `ic0.app`.
- The sender's name and icon come from the app origin's published metadata, and
  lead the title, so an app cannot pose as another in its own text.
- Internet Identity's worker gets the metadata with the rest of the content,
  and has no use for it.
- One wake-up does the whole job: mint the delegation where none is held,
  fetch the content, show it. A placeholder appears only when the mint takes
  longer than eight seconds, or when the wake-up would otherwise leave nothing
  on screen.
- A dismissal reaches a device only with its next wake-up, since nothing is
  pushed for the dismissal itself. So every wake-up also asks the apps about
  their other notifications still on screen, and closes those dismissed or
  expired. Its own notification comes first: the other questions run beside
  it, four at a time, and stop starting after two seconds, so a screen full of
  old notifications never holds up the new one.
- The worker reads what is on screen once, before it shows anything, because
  on Chrome, listing notifications right after showing one leaves the new one
  unclickable.
- A live notification replaces its copy under the same tag. Apple's WebKit
  ignores the tag, so there the old copy is closed first.
- A dismissed or expired notification is closed and nothing is shown. Apple's
  WebKit wants a notification for every push, so there a dismissed one is
  shown again, silently, under its own tag, and an expired one gets the
  placeholder.

## 4. Showing it through the app's own service worker

An app subscribes its own worker through `@icp-sdk/auth`
(`subscribeToNotifications`), from an installed web app or a browser tab. The
worker fetches the content as the signed-in user, which the library allows
because the caller is the recipient. It can then show the notification its own
way.

The chat sends the message's author and channel as metadata,
`[("sender", Text(principal)), ("channel", Text(id))]`. Its worker draws that author's avatar as the
notification's icon, and adds a reply field, so Bob can answer without opening
the app.

```mermaid
sequenceDiagram
    autonumber
    participant Push as Push service
    box rgba(148,163,184,0.12) Bob's device
        participant SW as Chat service worker
        actor User as Bob
    end
    participant II as Internet Identity
    participant App as Chat canister<br/>with the library

    rect rgba(249,115,22,0.16)
        Push-)SW: push { inbox_notification_id }
    end
    Note over SW: authClient.fetchNotificationPayload(event)
    Note over SW: reads what is on screen once, before showing anything
    par its own notification, first
        rect rgba(59,130,246,0.14)
            SW->>II: app_get_pwa_notification({ inbox_notification_id }), as Bob
            II-->>SW: Ok({ notification: [{ canister_id, id }] })
        end
        rect rgba(34,197,94,0.16)
            SW->>App: _internet_identity_notification_content(id), as Bob
            App->>App: the caller is the recipient
            App-->>SW: { title, body, url,<br/>metadata: [("sender", Text(alice))], dismissed },<br/>or null once it expired
        end
    and the app's other notifications on screen: four calls at a time, for two seconds
        loop each
            rect rgba(34,197,94,0.16)
                SW->>App: _internet_identity_notification_content(its id), as Bob
                App-->>SW: { ..., dismissed } or null
            end
        end
    end
    Note over SW: decided as soon as its own notification is in,<br/>with the other answers in by then
    SW->>User: close the other copies the app answered dismissed or expired
    par started by fetchNotificationPayload as it returns
        rect rgba(59,130,246,0.14)
            SW->>App: _internet_identity_notification_received(id), as Bob, if live
        end
    and
        rect rgba(59,130,246,0.14)
            SW->>II: app_remove_pwa_notification({ inbox_notification_id,<br/>not_shown?, frontend_origin? }), as Bob
        end
    end
    alt live
        SW->>SW: metadata.sender is Alice: draw her avatar
        SW->>User: showNotification("Alice in #35;main", { body, tag, icon: avatar,<br/>data: { canisterId, id, url, metadata }, actions: [Reply] }),<br/>replacing a copy in place (Apple's WebKit: closes it first)
    else dismissed
        SW->>User: close its copy, show nothing<br/>(Apple's WebKit: shown again, silently, under its tag)
    else expired
        SW->>User: close its copy, show nothing<br/>(Apple's WebKit: a generic notification)
    end

    alt Bob types a reply in the notification
        rect rgba(168,85,247,0.14)
            User->>SW: notificationclick { action: "reply", reply: text }
        end
        rect rgba(59,130,246,0.14)
            SW->>App: _internet_identity_notification_opened(id), as Bob
        end
        rect rgba(34,197,94,0.16)
            SW->>App: send(text), then mark_read(null), as Bob
        end
        alt sent
            SW->>User: the same notification again, silently,<br/>with "You: text" under it
        else could not be sent
            SW->>User: open the app with the reply in the composer
        end
    else Bob clicks the notification
        rect rgba(168,85,247,0.14)
            User->>SW: notificationclick
        end
        rect rgba(59,130,246,0.14)
            SW->>App: _internet_identity_notification_opened(id), as Bob
        end
        SW->>User: focus or open the app at the url
    end
```

Notes:

- The reply is an ordinary call to the chat canister, as the signed-in user.
  The worker holds the same session the app's pages do, so it needs nothing
  from Internet Identity to send it. The reply notifies Alice through the same
  flow, starting at section 1.
- Each wake-up is handled as in section 3: its own notification first, the
  other copies on screen asked about beside it, and everything decided in one
  step. The only difference is an expired notification on Apple's WebKit,
  which gets a generic notification instead of a placeholder.
- The app's worker reports received and opened itself. Internet Identity's
  worker never sees these notifications.

## Who trusts what

| Call | Who makes it | What the receiver checks |
| --- | --- | --- |
| `app_send_notification` | The library, as the app canister | The canister is in the sender list of the application's origin, and where a derivation origin is given, that origin lists the frontend in `/.well-known/ii-alternative-origins`. |
| `browser_get_notification`, `browser_remove_notification` | Internet Identity's worker | The call is signed with the browser's own key. |
| `prepare_notification_delegation`, `get_notification_delegation` | Internet Identity's worker | The call is signed with the key of one of the identity's browsers that receive notifications. |
| `app_get_pwa_notification`, `app_remove_pwa_notification` | The app's worker, as the signed-in user | The session belongs to the identity whose inbox it reads. |
| `_internet_identity_notification_content`, `_received`, `_opened` | Either worker | Internet Identity signed the `sender_info` for the app's derivation origin, or its frontend origin where none is set, and the recipient's account, or the caller is the recipient. |
