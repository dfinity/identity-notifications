# Notification flow

How a notification travels from an app's canister to a user's device and back:
what each party calls, what it checks, and what it remembers. The library is
the part an app links into its canister. Internet Identity decides who
receives a notification and wakes their devices. A service worker on the device
fetches the content from the app and shows it.

There are two ways a notification reaches the screen, and this document follows
both:

- **Through Internet Identity's service worker.** The default. Internet
  Identity's own worker fetches the content and shows it under the app's name.
- **Through the app's own service worker.** An installed web app that subscribed
  with `@icp-sdk/auth` gets its own wake-ups, fetches the content as the
  signed-in user, and shows it its own way. The chat app is the example: it
  draws the sender's avatar from the notification's metadata, and replies
  inline from the notification.

## Parties

| Party | What it is |
| --- | --- |
| App canister | The app's backend, with this library linked in. It sends notifications and answers for their content. |
| Library | This package. It queues, batches and retries sends, stores the content until it expires, and serves it to the device that asks. |
| Internet Identity | The II canister. It checks that the app may send, finds the recipient's devices, and sends each one a wake-up. |
| App origin | The app's frontend origin. Its `/.well-known/ii-notification-senders` names the canisters that may send for it. |
| Push service | The browser vendor's Web Push relay that a device's subscription names. It only ever carries an encrypted wake-up. |
| II service worker | Internet Identity's worker on the device, for every browser without an installed web app of its own. |
| App service worker | The installed web app's own worker, using `@icp-sdk/auth`. |

The content never travels through Internet Identity or the push service. A
wake-up names an inbox entry and nothing else, and the device fetches the title,
body and metadata from the app canister itself.

## 1. Sending

The app calls `send` and returns. The library collects sends for a short
window and hands them to Internet Identity as one batch.

```mermaid
sequenceDiagram
    autonumber
    participant Sender as Sender's browser
    participant App as App canister
    participant Lib as Library
    participant II as Internet Identity
    participant Origin as App origin

    Sender->>App: send(text) as the sender
    App->>Lib: send(recipient, notification)
    Note over Lib: title, body, url, key and metadata,<br/>here metadata = { sender: Text(sender principal) }
    Lib->>Lib: store the content, queue the send
    Note over Lib: a timer flushes the queue after a short coalesce window

    Lib->>II: app_send_notification(origin, derivation origin, batch)
    II->>Origin: GET /.well-known/ii-notification-senders (cached)
    Origin-->>II: { senders: [app canister] }

    alt the app canister is not listed
        II-->>Lib: Err(NoSuchSender)
        Lib->>Lib: report misconfigured, try the batch again a minute later
    else the sender list is still being fetched
        II-->>Lib: Ok, every notification Deferred
        Lib->>Lib: try again at the time II asked for
    else listed
        II->>II: validate, put the batch in the backlog
        II-->>Lib: Ok(not accepted, with a reason each)
        Lib->>Lib: accepted ones wait for a pull until they expire
        Lib->>Lib: refused ones get one more attempt later in their window
    end
```

What each side keeps:

- **The library** keeps the content of every notification until it expires, so
  any device woken for it can still fetch it. A send under a `key` replaces the
  earlier one with that key. `dismiss` takes a notification back. The ones
  still queued are not sent, and devices woken for one already sent leave it
  alone.
- **Internet Identity** keeps only which notification to deliver to which
  identity, never its text.

## 2. Delivery through Internet Identity's service worker

While the recipient's identity allows the app to notify it, Internet Identity
puts an entry in the inbox of each of its browsers registered for
notifications, and sends a wake-up for it. The worker turns the wake-up into a notification by fetching the content
from the app, with a delegation Internet Identity mints for that one purpose.

```mermaid
sequenceDiagram
    autonumber
    participant II as Internet Identity
    participant Push as Push service
    participant SW as II service worker
    participant App as App canister and library
    actor User

    II->>II: deposit an inbox entry for the browser
    II->>Push: wake-up, encrypted for the browser, naming the entry
    Push->>SW: push event, decrypted by the browser

    SW->>II: browser_get_notification(entry), signed with the browser's key
    II-->>SW: app canister, notification id, origin, account

    opt no pull delegation held for this app and account
        SW->>SW: show a placeholder notification
        SW->>II: prepare_notification_delegation, then get_notification_delegation
        II-->>SW: a delegation for pulling only, and signed caller info
    end

    SW->>App: _internet_identity_notification_content(id), with II's caller info
    App->>App: check II signed it, for this app's origin, for the recipient's account
    alt dismissed or expired
        App-->>SW: none
        SW->>SW: close any copy on screen
        SW->>II: browser_remove_notification(entry)
    else
        App-->>SW: title, body, url
        SW->>User: "App name · title", body, the app's icon
        SW->>App: _internet_identity_notification_received(id)
        SW->>II: browser_remove_notification(entry)
    end

    User->>SW: click
    SW->>User: open the url, where the app allows it, or the app
    SW->>App: _internet_identity_notification_opened(id), same delegation
```

Notes:

- The pull delegation can read notifications and nothing else. Its principal is
  derived from the account's seed but is not the account's principal. The app
  reads the account from the caller info, which the IC verifies before the call
  runs. The caller principal carries no authority.
- The sender's name and icon come from the app origin's published metadata, and
  lead the title, so an app cannot pose as another in its own text.
- Metadata is not shown here. Internet Identity's worker has no use for it.

## 3. Delivery through the app's own service worker: the chat app

An installed web app subscribes its own worker through `@icp-sdk/auth`
(`subscribeToNotifications`). For that browser, Internet Identity then sends
the wake-up to the app's worker instead of its own. The worker fetches the
content as the signed-in user, which the library allows because the caller is
the recipient. It can then show the notification its own way.

The chat app sends the message's author as metadata, `{ sender: Text(principal) }`.
Its worker draws that author's avatar as the notification's icon, and adds a
reply field, so the recipient can answer without opening the app.

```mermaid
sequenceDiagram
    autonumber
    participant II as Internet Identity
    participant Push as Push service
    participant SW as Chat service worker
    participant App as Chat canister and library
    actor User

    II->>II: deposit an inbox entry for the installed app
    II->>Push: wake-up, encrypted for the app's subscription
    Push->>SW: push event

    SW->>SW: authClient.fetchNotificationPayload(event)
    activate SW
    SW->>II: app_get_pwa_notification(entry), as the signed-in user
    II-->>SW: chat canister, notification id
    SW->>App: _internet_identity_notification_content(id), as the user
    App->>App: check the caller is the recipient
    App-->>SW: title, body, url, metadata { sender }, dismissed
    deactivate SW

    alt dismissed
        SW->>SW: show nothing, where the browser allows it
        SW->>II: app_remove_pwa_notification(entry)
    else
        SW->>SW: draw the sender's avatar from metadata.sender
        SW->>User: notification with the avatar icon and a Reply field
        SW->>App: _internet_identity_notification_received(id)
        SW->>II: app_remove_pwa_notification(entry)
    end

    alt the user types a reply in the notification
        User->>SW: notificationclick, action reply, with the text
        SW->>App: _internet_identity_notification_opened(id)
        SW->>App: send(text), then mark_read, as the user
        alt sent
            SW->>User: the same notification again, quietly, with "You: text" under it
        else could not be sent
            SW->>User: open the app with the reply in the composer
        end
    else the user clicks the notification
        User->>SW: notificationclick
        SW->>App: _internet_identity_notification_opened(id)
        SW->>User: focus or open the app at the url
    end
```

Notes:

- The reply is an ordinary call to the chat canister, as the signed-in user.
  The worker holds the same session the app's pages do, so it needs nothing
  from Internet Identity to send it. The reply notifies the other members of
  the room through the same flow, starting at section 1.
- A browser that wants a visible notification for every push, such as Safari,
  gets the dismissed notification shown again, quietly, under its own tag. The
  next wake-up closes it.
- The app's worker reports received and opened itself. Internet Identity's
  worker never sees these notifications.

## Who trusts what

| Call | Who makes it | What the receiver checks |
| --- | --- | --- |
| `app_send_notification` | The library, as the app canister | The canister is in the origin's published sender list. |
| `browser_get_notification`, `browser_remove_notification` | Internet Identity's worker | The call is signed with the browser's own key. |
| `app_get_pwa_notification`, `app_remove_pwa_notification` | The app's worker, as the signed-in user | The session belongs to the identity whose inbox it reads. |
| `_internet_identity_notification_content`, `_received`, `_opened` | Either worker | Internet Identity signed the caller info for this app's origin and the recipient's account, or the caller is the recipient. |
