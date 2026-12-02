# Changelog

## Next

* Breaking change: the app owns the library's stable state. It declares
  `let notificationState : NotificationState.State;`, initialised in its
  migration chain with `NotificationState.initState()` from
  `mo:identity-notifications/State`, and passes it to the mixin:
  `include Notifications<system>(notificationState)`. The mixin keeps no stable
  state of its own. An upgrade from an earlier version starts from a fresh
  state: its migration discards the fields the mixin declared before.
* `notification_capacity_mb` counts content in UTF-8 bytes, as Rust does.
  Title, body, url and metadata were counted in characters, so text that is
  not ASCII, such as emoji, filled up to four times the memory the ceiling
  allowed.
* A notification can carry `metadata`: data for the app's own service worker,
  delivered with the content to the recipient's devices and never shown by
  Internet Identity. It is an ICRC-3 map from text to `Types.Value`, so typed values
  and binary data need no encoding of the app's own, and everything in it counts
  toward `notification_capacity_mb`.
* Breaking change: `Types.Notification` has a new field, `metadata`, and a
  Motoko record has no defaults, so every notification an app builds needs
  `metadata = null` where it sets none.
* An app's own service worker can now read a notification's content and
  report it received and opened, as the recipient. `@icp-sdk/auth` calls these
  endpoints as the signed-in user, without Internet Identity's caller info,
  where an installed web app delivers its own notifications. Every other caller
  is still refused.
* Breaking change: `Types.Misconfigured` has a new case, `#notListedFrontend`,
  so a `switch` over it that names every case needs one more.
* A frontend that signs in with a `derivationOrigin`, such as one frontend of a
  suite, can now send notifications to the users of the application at that
  origin. Set the optional `notification_derivation_origin` variable to it: a
  send names it as the application the notifications are for, and a pull is
  answered when Internet Identity's caller info names it, since that is the
  origin it mints the pull for. Unset, nothing changes. An application that does
  not list the frontend among its alternative origins is reported as
  `#notListedFrontend` under `misconfigured`, and its notifications wait in the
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

* `send` checks every field and fixes what does not fit rather than refusing
  the notification: a title is one line of at most 128 characters, a body at
  most 1024, a url at most 2048, a funnel at most 64, longer text is cut
  without an ellipsis of its own (the system showing it adds one), and control
  characters and bidi overrides are removed from every text field. Line
  breaks, Unicode's line and paragraph separators included, become spaces in a
  title and `\n` in a body. A blank title goes out blank. These bound what one
  call can store, so code that passes user input straight through cannot push
  other notifications out with one large body.
* `forgetFunnel` cleans the name it is given as `send` cleans a funnel, so
  the name the app sent finds its row.
* A `url` is best given as a path, such as `/chats/7`: the library stores it
  and puts `notification_origin` in front of it when a device pulls the
  content, so the app never needs its own origin, and queued notifications
  follow a switch between frontends of one derivation origin. An absolute url
  on `notification_origin` is stored as its path, `chats/7` is read as
  `/chats/7`, and spaces and characters that are not ASCII are
  percent-encoded. An absolute `https://` url elsewhere is kept; any other
  scheme, or `//host`, is dropped, so a tap opens the app's root.
* Breaking change: `Types.Notification.body` is a `?Text`, and so is
  `Types.Content.body`, `opt text` in the candid, so a worker passes no body rather
  than an empty one.
* Breaking change: `Types.Notification.expiresAt`, an instant, is now
  `expiresIn`, a `Time.Duration` from `mo:core/Time` counted from when the
  notification is sent.
  Unset is the default hour, less than five minutes is raised to five
  minutes, and more than a day is cut to a day.
* Metadata nested more than 8 deep is dropped on its own, and the rest of the
  notification is sent; the whole notification was dropped.
* A notification for the anonymous principal is dropped, and counted.
* Breaking change: `metrics()` reports errors. `Types.Bucket` has `errors`, how often
  each `Types.ErrorKind` happened in that hour, and `Types.Metrics` has `recentErrors`, the
  last 50 as `Types.ErrorSeen`, newest first, an exact repeat updating its entry. They
  cover input `send` fixed, refusals and failed calls to Internet Identity, the
  configuration problems `misconfigured` reports, now counted once per attempt,
  and notifications lost without any channel showing them. `recentErrors`
  holds user data, so a method an app writes to expose metrics returns what it
  derives from them, not `Types.Metrics` as it is.
* Breaking change: the mixin takes a second argument, `onError`, a function
  called with each error from the library's own timer, never inside `send`. At
  most 100 reports wait for it. `null` keeps to `metrics()`.

### Upgrading from 0.3

1. Declare the library's state and pass it to the mixin, with `null` or an
   error handler:

   ```motoko
   import NotificationState "mo:identity-notifications/State";

   actor {
     let notificationState : NotificationState.State;
     include Notifications<system>(notificationState, null);
     // ...
   };
   ```

2. Add `metadata = null;` to every notification the app builds, make its
   `body` a `?Text`, replace `expiresAt` with `expiresIn`, and give `url` as a
   path where it is on the app's own frontend.
3. Return what the app derives from `notifications.metrics()` in any method
   that exposes it, rather than `Types.Metrics` with its `recentErrors`.
4. Handle `#notListedFrontend` in any `switch` over `Types.Misconfigured` that
   names every case.
5. 0.3 kept its state as stable fields of the app's actor, which an upgrade has
   to drop explicitly, and could not be used with an enhanced-migration chain.
   Set one up (`[canisters.<name>.migrations] chain = "<dir>"` in `mops.toml`,
   and the app's own stable fields declared without initializers), with this as
   its first file, named by the current UTC time (`YYYYMMDD_HHMMSS.mo`). It drops
   the queued notifications and the metrics so far, and initialises
   `notificationState`.

   ```motoko
   import Map "mo:core/Map";
   import PriorityQueue "mo:core/PriorityQueue";
   import NotificationState "mo:identity-notifications/State";

   // Drops the state the identity-notifications 0.3 mixin kept as stable fields
   // of the actor, and starts the state 0.4 takes as a parameter. Notifications
   // still queued and the metrics so far are dropped.
   module {
     type Entry = {
       id : Nat64;
       recipient : Principal;
       var lane : Nat;
       var expiresAt : Int;
       var dueAt : Int;
       var stage : { #nowhere; #waiting; #parked; #accepted };
       var retried : Bool;
       var received : Bool;
       var opened : Bool;
       queuedHour : Int;
       funnel : ?Text;
     };

     type Counts = {
       var queued : Nat;
       var accepted : Nat;
       var received : Nat;
       var opened : Nat;
       var dropped : Nat;
       var deferred : Nat;
     };

     type OldActor = {
       outbox : {
         ready : { lanes : [PriorityQueue.PriorityQueue<Entry>] };
         parked : Map.Map<(Int, Nat64), Entry>;
         accepted : Map.Map<(Int, Nat64), Entry>;
         content : Map.Map<Nat64, { title : Text; body : Text; url : ?Text }>;
         entries : Map.Map<Nat64, Entry>;
         var counter : Nat64;
         var idSeed : Nat64;
         var bytes : Nat;
         var queued : Nat;
       };
       pipeline : {
         hours : Map.Map<Int, Counts>;
         funnels : Map.Map<Text, Counts>;
       };
       var batchLimit : Nat;
       var misconfigured : ?{
         why : { #origin; #sender; #notAuthorizedSender };
         since : Int;
       };
       var seeded : Bool;
     };

     type NewActor = { notificationState : NotificationState.State };

     public func migration(_ : OldActor) : NewActor {
       { notificationState = NotificationState.initState() };
     };
   };
   ```

## 0.3.2

* Security fix: the three endpoints Internet Identity calls now check the
  account its signed caller info names against the notification's recipient.
  Internet Identity gives each consenting browser a pull delegation for its own
  account, so until now any user of an app could read, receipt and open every
  other user's notifications from that app. An id is derived from the recipient
  and the key, so naming someone else's notification took no guessing.
* A notification an app sets no `expiresAt` on is now kept for an hour instead
  of five minutes, matching Internet Identity's own default. The five minutes
  was the window Internet Identity has to post a wake-up, which is not how long
  the notification is worth showing: a browser that is woken later still finds
  the content to show. A deadline past the day Internet Identity keeps one for
  is cut to that.
* An upgraded canister reads its environment variables again, so a changed
  `notification_sender`, `notification_origin` or `notification_capacity_mb`
  takes effect on upgrade rather than keeping what the installing version read.

## 0.3.1

* The README links the Rust crate instead of documents that are no longer in
  the repository.

## 0.3.0

* Breaking change: depends on `core` 2.6.2, so an app resolves `core` 2.6.2 or
  later. 0.2.0 did not compile against `core` 2.6, which Mops picks for the
  library when the app depends on it: `field fromBlob does not exist in type
  Blob`.
* Uses `core`'s `toX` conversions in place of the `fromX` ones it deprecates,
  so the library compiles without warnings against `core` 2.6.2.

## 0.2.0

* Breaking change: requires moc 2.0.0 or later.
  `_internet_identity_notification_content` is a query, which is how Internet
  Identity calls it, so content pulls now succeed: 0.1.0 declared it an update,
  and Internet Identity's query calls to it were rejected.
* The chat demo compiles again: its notification sets `funnel`.
* The library compiles without warnings on moc 2.0.0, so an app that includes
  it no longer sees its dot-notation suggestions.

## 0.1.0

* First release. `send` notifies Internet Identity users from a Motoko canister;
  the library assigns notification ids, batches and retries delivery, serves
  the content Internet Identity pulls back, and keeps delivery metrics.
