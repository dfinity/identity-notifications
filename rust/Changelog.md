# Changelog

## Next

## 0.2.0

* Breaking change: `Memories` has two new fields: `state`, the memory the
  library keeps its storage format and counters in, and `pauses`, the
  recipients it pauses. A canister upgrading from
  0.1.x starts with an empty outbox and empty metrics: notifications still
  queued are dropped, nothing is migrated, and nothing traps. `misconfigured`
  and the learned batch limit start over on every upgrade.
* A notification can carry `metadata`: data for the app's own service worker,
  delivered with the content to the recipient's devices and never shown by
  Internet Identity. It is an ICRC-3 map from text to `Value`, so typed values
  and binary data need no encoding of the app's own, and everything in it counts
  toward `notification_capacity_mb`.
* An app's own service worker can now read a notification's content and
  report it received and opened, as the recipient. `@icp-sdk/auth` calls these
  endpoints as the signed-in user, without Internet Identity's caller info,
  where an installed web app delivers its own notifications. Every other caller
  is still refused.
* Breaking change: `Misconfigured` has a new variant, `NotListedFrontend`, so
  a `match` over it that names every variant needs one more.
* A frontend that signs in with a `derivationOrigin`, such as one frontend of a
  suite, can now send notifications to the users of the application at that
  origin. Set the optional `notification_derivation_origin` variable to it: a
  send names it as the application the notifications are for, and a pull is
  answered when Internet Identity's caller info names it, since that is the
  origin it mints the pull for. Unset, nothing changes. An application that does
  not list the frontend among its alternative origins is reported as
  `NotListedFrontend` under `misconfigured`, and its notifications wait in the
  outbox, as they do for an unlisted sender.
* A batch refused for an unlisted sender or an unlisted frontend is tried
  again a minute later, instead of at the next two-second flush, and still
  without spending the notification's second attempt. Only the application's
  operator can fix either, so the calls in between spent cycles on the same
  answer.
* `misconfigured` is cleared once Internet Identity accepts a notification, so
  `metrics()` stops reporting a misconfiguration the operator has fixed. A
  batch it defers whole, as it does while it fetches the application's sender
  list, confirms nothing and leaves it reported.
* Expired content is freed, and counted as dropped where no channel showed it,
  while the configuration is broken too, instead of waiting for it to be
  fixed: the outbox still wakes for each accepted notification's expiry, and
  for nothing else until the configuration works.
* At the capacity ceiling, a send evicts only what it needs the room of, in
  one order: notifications waiting to be sent or for a later attempt that no
  channel has shown, the lowest urgency first and within it the soonest to
  expire; then, as a last resort, accepted ones and those a channel has shown,
  the soonest to expire first. A batch out with Internet Identity is never
  evicted. A send that would not fit even then evicts nothing and is refused,
  and a replaced notification's old size is counted once. A backlog parked by
  a refused configuration no longer keeps an urgent notification out, and
  accepted content no longer refuses every send until it expires.
* A notification evicted to make room before any channel showed it is counted
  as dropped in the hour it was sent, whether or not Internet Identity had
  taken it.
* `dismiss` deletes a notification Internet Identity does not have yet, waiting
  to be sent or for a later attempt, content included, unless it has an
  earlier send under the same key, whose devices may still pull the content.
  One it has stays, marked dismissed, until it expires. One out with a batch is deleted when
  Internet Identity does not accept it, and kept marked dismissed when it does.
* A notification Internet Identity asks to retry at or past its expiry is
  dropped at once, and counted as dropped, rather than parked for a retry it
  could not make.
* A notification a channel reports showing or opening during its second
  attempt is settled, and counted, as accepted when that attempt fails, so its
  content stays until it expires for the devices still to pull it, and it is
  not counted as dropped.
* A notification past its expiry reads as gone: its content is not served,
  and a receipt or an open for it is not counted, whether or not a flush has
  removed it yet. The outbox also wakes when accepted content expires, so an
  idle canister frees that room.
* A pull's origin is compared in Internet Identity's spelling of the configured
  origin, which now covers a `.raw` gateway subdomain and one with `_` in it.
* A receipt or an open a channel reports while its notification is in a batch
  being sent is counted, and kept by the batch's outcome. It was lost, so the
  notification counted as dropped when it expired, as if no channel had shown
  it.

* `send` checks every field and fixes what does not fit rather than refusing
  the notification: a title is one line of at most 128 characters, a body at
  most 1024, a url at most 2048, a funnel at most 64, longer text is cut
  without an ellipsis of its own (the system showing it adds one), and control
  characters and bidi overrides are removed from every text field. Line
  breaks, Unicode's line and paragraph separators included, become spaces in a
  title and `\n` in a body. A blank title goes out blank. These bound what one
  call can store, so code that passes user input straight through cannot push
  other notifications out with one large body.
* `forget_funnel` cleans the name it is given as `send` cleans a funnel, so
  the name the app sent finds its row.
* A `url` is best given as a path, such as `/chats/7`: the library stores it
  and puts `notification_origin` in front of it when a device pulls the
  content, so the app never needs its own origin, and queued notifications
  follow a switch between frontends of one derivation origin. An absolute url
  on `notification_origin` is stored as its path, `chats/7` is read as
  `/chats/7`, and spaces and characters that are not ASCII are
  percent-encoded. An absolute `https://` url elsewhere is kept; any other
  scheme, or `//host`, is dropped, so a tap opens the app's root.
* Breaking change: `Notification::body` is an `Option<String>`, and so is
  `Content::body`, `opt text` in the candid, so a worker passes no body rather
  than an empty one.
* Breaking change: `Notification::expires_at`, an instant, is now
  `expires_in`, a `std::time::Duration` from when the notification goes out.
  Unset is the default hour, less than five minutes is raised to five
  minutes, and more than a day is cut to a day.
* Metadata nested more than 8 deep is dropped on its own, and the rest of the
  notification is sent; the whole notification was dropped.
* A notification for the anonymous principal is dropped, and counted.
* Breaking change: `metrics()` reports errors. `Bucket` has `errors`, how often
  each `ErrorKind` happened in that hour, and `recent_errors()` returns the
  last 50 as `ErrorSeen`, newest first, an exact repeat updating its entry. They
  cover input `send` fixed, refusals and failed calls to Internet Identity, the
  configuration problems `misconfigured` reports, now counted once per attempt,
  and notifications lost without any channel showing them. `metrics()` holds
  counts and the funnel names the app chose, so an app can expose it publicly
  once those names are fit to publish; `recent_errors()` holds user data, and is
  for the app's operators alone.
* A notification can be held before it goes out: `Notification::delay`, a
  `Duration` counted from the send, parks it until then, and `dismiss` deletes
  it while it is held. Its `expires_in` counts from when it goes out. An app uses it to give a recipient who is looking at the
  app time to read a message before their other devices are notified. More
  than an hour is cut to an hour, counted as `ErrorKind::DelayTooLong`. A
  resend under the same key before it goes out replaces the content and goes
  out at the earlier of the two times, so it never postpones one.
* A recipient Internet Identity refuses, with no channel or no such recipient,
  is paused, and that notification is dropped. A send to a paused recipient is
  not queued, and counts only `Counts.paused`. The pause lasts ten minutes
  after the first refusal, doubles every four days the recipient stays
  unreachable, and reaches a day after about a month; the next send after it
  tests the recipient again. A notification Internet Identity accepts ends the
  pause, and so does `resume(recipient)`. Up to a million recipients are
  paused at once; past that, the pause that ends soonest makes room.
* A resend never moves a notification before a time Internet Identity's answer
  set: a retry it asked for, or the minute's wait after it refused the
  application's configuration.
* Breaking change: `init` takes a third argument, `on_error`, a function called
  with each error from the library's own timer, never inside `send`. At most
  100 reports wait for it. `None` keeps to `metrics()`.

### Upgrading from 0.1

1. Pass two more `MemoryId`s, ones nothing else in the canister uses, as
   `Memories.state` and `Memories.pauses`, and `None`, or an error handler, as `init`'s third
   argument.
2. Handle `Misconfigured::NotListedFrontend` in any `match` that names every
   variant.
3. Wrap each notification's `body` in `Some`, replace `expires_at` with
   `expires_in`, and give `url` as a path where it is on the app's own
   frontend.
4. Nothing to migrate: on the upgrade the outbox and the metrics start empty,
   notifications still queued are dropped, and nothing traps.

## 0.1.2

* A receipt, and a drop after Internet Identity was unreachable twice, count
  in the hour the notification was sent and in its funnel, like every other
  step. Funnels report `received`, and an hour no longer shows more received
  than accepted.
* Security fix: the three endpoints Internet Identity calls now check the
  account its signed caller info names against the notification's recipient.
  Internet Identity gives each consenting browser a pull delegation for its own
  account, so until now any user of an app could read, receipt and open every
  other user's notifications from that app. An id is derived from the recipient
  and the key, so naming someone else's notification took no guessing.
* A notification an app sets no `expires_at` on is now kept for an hour instead
  of five minutes, matching Internet Identity's own default. The five minutes
  was the window Internet Identity has to post a wake-up, which is not how long
  the notification is worth showing: a browser that is woken later still finds
  the content to show. A deadline past the day Internet Identity keeps one for
  is cut to that.

## 0.1.1

* The README links the Motoko package instead of documents that are no longer
  in the repository.

## 0.1.0

* First release. `send` notifies Internet Identity users from a Rust canister;
  the library assigns notification ids, batches and retries delivery, serves
  the content Internet Identity pulls back as a query, and keeps delivery
  metrics in stable memory. Requires `ic-cdk` 0.20.1 or later.
