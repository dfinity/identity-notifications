# Notification chat

One chat room, kept by this canister, which also serves the web page. Anyone
signed in with Internet Identity may join. Every message notifies every other
member through Internet Identity's notifications.

## Calling conventions

- `join`, `leave`, `send`, `mark_read` and `claim_name` are updates and need
  a signed caller: the anonymous principal is refused with `sign in first`.
  The queries `room`, `notification_metrics`, `notification_config` and
  `get_api_doc` take any caller; `read_up_to` answers for its caller.
- Every timestamp (`joined_at`, `read_at`, `at`, `start`, `since`) is a `nat64` of
  nanoseconds since the Unix epoch.
- Text is UTF-8. A message is cut to its first 500 characters, a name to its
  first 32; neither is refused for length.
- Refusals are traps whose message is one of the quoted phrases below.

## Methods

- `join : () -> ()` puts the caller in the room, which is what makes them a
  recipient of what others send. Joining again changes nothing. Refused with
  `the room is full` once 100 principals are in.
- `leave : () -> ()` takes the caller out, which is what stops the
  notifications. Nothing happens for a caller who is not in.
- `send : (text) -> ()` posts a message. Refused with `join the room first`
  for a caller who is not in. It notifies every other member except one who
  called `mark_read` in the last 10 seconds, who is looking at the room: the
  title is the writer's name, or the ends of their principal without one; the
  body is the text; the link is this app's origin; its metadata, which only the
  recipient reads, is the map `{ sender: <the writer's principal as text> }`. Every member has one notification for
  the room (key `messages`): a newer message replaces the one before it, still
  undelivered or already shown. It is worth delivering for a day.
- `mark_read : (opt nat64) -> ()` says the caller has read up to the message
  at that time, or up to now where it is null. It becomes their read position,
  which never moves back. Their notification for the room is dismissed unless
  a message from somebody else came in after it. The call's time becomes the
  member's `read_at`. The page calls it while it has focus and is scrolled to
  the end, and every 5 seconds while it is visible, has focus and had input in
  the last minute, with its read position where nothing new was read.
- `read_up_to : () -> (nat64) query` returns the caller's read position: the
  time of the newest message they have read, zero for none. Messages from
  others after it are unread, on every device of theirs.
- `claim_name : (text) -> (text)` names the caller, replacing any name they
  had, and returns the name given: as written when nobody else holds it,
  otherwise the first free one of `name_1`, `name_2`, … Names are compared
  without regard to case. Refused with `a name needs at least one character`
  for blank input. A name is kept until the caller claims another.
- `room : () -> (Room) query` returns the members with when they joined and
  last read the room, the
  newest 100 messages oldest first (`from`, `at`, `text`), and `names`: the
  claimed names of the members and of whoever wrote a message still shown.
  Nothing announces a new message to a caller; read the room again (the page
  reads it every three seconds).
- `notification_metrics : () -> (Metrics) query` returns the notification
  library's delivery counts per hour (`queued`, `accepted`, `received`,
  `opened`, `dropped`, `deferred`), the backlog waiting to be accepted, and
  the last misconfiguration it noted, which stays noted after a fix.
- `notification_config : () -> (NotificationConfig) query` returns the origin
  notifications are sent for and the Internet Identity canister they go
  through, each null where unset. While either is unset, every send is
  counted and dropped.
- `http_request` serves the page, its service worker (`/sw.js`), its web app
  manifest and icons, and the `/.well-known/` files.
- `_internet_identity_notification_content`, `_received` and `_opened` exist
  for Internet Identity alone, which signs its calls; any other caller gets
  null or nothing.

## What persists and what can be undone

- A message cannot be edited or deleted. It leaves the room once 100 newer
  ones have arrived.
- A canister upgrade keeps the room (members and messages), the names, the
  read positions and the notification library's state.
- There are no fees, tokens or transfers: no call costs the caller anything
  beyond the call itself.

## Notifications

A member is notified only where they allowed this app to notify them in
Internet Identity, on a browser registered for push, and only while the
canister is configured as `notification_config` reports. Where the page's
service worker is subscribed, it shows the notification with the writer's
avatar and a reply field, and sends a reply as the signed-in user (`send`, then
`mark_read`). What became of each notification is in `notification_metrics`.
