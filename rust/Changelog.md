# Changelog

## Next

* Breaking change: `Memories` has a new field, `state`, a fourth memory the
  library keeps its storage format and counters in. A canister upgrading from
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

### Upgrading from 0.1

1. Pass a fourth `MemoryId`, one nothing else in the canister uses, as
   `Memories.state`.
2. Handle `Misconfigured::NotListedFrontend` in any `match` that names every
   variant.
3. Nothing to migrate: on the upgrade the outbox and the metrics start empty,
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
