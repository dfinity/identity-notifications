# Changelog

## Next

* `dismiss` keeps a notification's content, marked `dismissed` in the new
  field of `Content`, until it expires, instead of deleting it. A device woken
  for it then leaves what is on screen alone rather than showing a generic
  notification for content it could not find. Only the recipient reads a
  dismissed notification; Internet Identity's pull finds none, as before. One
  not yet sent is never sent, as before.
* Sending again under a key while the notification waits to be sent, or to be
  tried again, updates it in place: new content, a later expiry, and a refused
  one keeps its retry state. Once it is out with a batch or accepted, it is a
  new send with state of its own, and the answer to the earlier batch settles
  nothing. A resend during a send reused the earlier attempt, and a resend
  after acceptance carried over its receipt, open and attribution.
* A dismissed notification is never counted as dropped: not when it expires
  after Internet Identity took it, not when a retry finds it past its expiry,
  and not when the attempt it was dismissed during fails.
* Breaking change: `Content` has a new field, `dismissed`, so code that builds
  one names it too.
* A notification can carry `metadata` for the app's own service worker, such
  as the id of the user who sent a message so it can draw their avatar: an
  ICRC-3 map of names to `Value`s, so typed values and binary data need no
  encoding of the app's own. It is stored with the content and returned by
  `_internet_identity_notification_content` in the new `metadata` field of
  `Content`, so only the recipient reads it, and Internet Identity never shows
  it. It counts toward `notification_capacity_mb` with every name and value it
  holds, and one nesting deeper than `METADATA_DEPTH_LIMIT` is refused like a
  notification over the ceiling.
  Content stored by an earlier version reads back without metadata.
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
* At the capacity ceiling, a notification waiting for a later attempt is shed
  along with those waiting to be sent: the lowest urgency first, and within it
  the soonest to expire. A backlog parked by a refused configuration no longer
  keeps an urgent notification out.
* A notification deferred past its expiry is cleaned up when it expires,
  rather than at the retry.
* A notification a channel reports showing during its second attempt is
  settled as accepted when that attempt fails, so its content stays until it
  expires for the devices still to pull it, and it is not counted as dropped.
* A pull's origin is compared in Internet Identity's spelling of the configured
  origin, which now covers a `.raw` gateway subdomain and one with `_` in it.
* A receipt or an open a channel reports while its notification is in a batch
  being sent is counted, and kept by the batch's outcome. It was lost, so the
  notification counted as dropped when it expired, as if no channel had shown
  it.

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
