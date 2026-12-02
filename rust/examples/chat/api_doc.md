# Notification chat

A chat in channels, kept by this canister, which also serves the web page.
There is a main channel, and anyone signed in with Internet Identity may
create, join and leave public channels. Every message notifies the channel's
other members through Internet Identity's notifications.

## Calling conventions

- `arrive`, `resume_notifications`, `leave_all`, `create_channel`, `join`,
  `leave`, `send`, `mark_read`, `looking_at` and `claim_name` are updates and need a signed
  caller: the anonymous principal is refused with `sign in first`. The
  queries `channels`, `channel`, `notification_stats`, `notification_config`
  and `get_api_doc` take any caller; `channels` and `channel` answer the
  caller's membership, unread count and read position, which are empty for
  an anonymous one.
- A channel is named by its id, a `nat64`. The main channel's is 0, and ids
  are never reused.
- Every timestamp (`created_at`, `expires_at`, `joined_at`, `at`, `start`,
  `since`) is a `nat64` of nanoseconds since the Unix epoch.
- A message has a number, `seq`, its place in its channel: 1 for the first,
  one more for each after it. Read positions (`read_up_to`, `newest_seq`,
  `mark_read`'s argument) are message numbers, zero for none.
- Text is UTF-8. A message is cut to its first 500 characters, a channel's
  name and a person's name to their first 32; none is refused for length.
  Names lose control, bidirectional-formatting and zero-width characters
  before anything else, so two names that look alike are the same name.
- Refusals are traps whose message is one of the quoted phrases below.

## Methods

- `arrive : () -> ()` is called by the page on every sign-in. It ends any
  pause on notifications to the caller, which Internet Identity refusing to
  reach them starts. The first one puts the caller in the main channel; later
  ones change nothing, so somebody who left the main channel stays out of it.
- `resume_notifications : () -> ()` ends any pause on notifications to the
  caller. The page calls it once it has turned notifications on, by consent
  or by subscribing this browser.
- `leave_all : () -> ()` takes the caller out of every channel, which is what
  stops their notifications, dismisses the ones they still had, and forgets
  their arrival, so their next `arrive` puts them in the main channel again.
  The page calls it on sign-out.
- `create_channel : (text) -> (nat64)` creates a public channel with the
  caller as its first member and returns its id. The name is trimmed. Refused
  with `a channel name needs at least one character` for a blank name, with
  `a channel with that name exists` where one does, compared without regard
  to case (the main channel is named `main`), and with `there are 50 channels
already` while there are 50, the main one included.
- `join : (nat64) -> ()` puts the caller in a channel, which is what makes
  them a recipient of what others send there. Joining again changes nothing.
  Refused with `no such channel`; a channel has no limit on its members.
- `leave : (nat64) -> ()` takes the caller out of a channel and dismisses
  their notification for it. Nothing happens for a caller who is not in.
- `send : (nat64, text) -> ()` posts a message. Refused with `no such
channel`, or `join the channel first` for a caller who is not in. It
  notifies the other members, at most the 1000 most recently active
  (who last joined, wrote, read or looked at the channel): the title is the writer's name, or the ends
  of their principal without one, then `in #` and the channel's name; the body
  is the text; the link opens the channel, at this app's origin, under `/c/`
  and the id, or at the root for the main channel; its metadata, which only
  the recipient reads, is the map `{ sender: <the writer's principal as text>,
channel: <the channel's id as text>, seq: <the message's number as text>,
name: <the writer's name, where they claimed one> }`. Every member has one notification per channel (key
  `channel-` and the id): a newer message replaces the one before it, still
  undelivered or already shown. It is worth delivering for a day. A member
  whose page reported looking at the channel in the last 40 seconds is sent
  it at most 30 seconds later, unless their `mark_read` dismissed it by then:
  a newer message replaces the content of one still held without postponing
  it, and one sent to them while they are not looking sends it at once.
- `mark_read : (nat64, opt nat64) -> ()` says the caller has read the
  channel up to the message with that number, or up to the newest where it
  is null. It
  becomes their read position there, which never moves back. Their
  notification for the channel is dismissed unless a message from somebody
  else came in after it. Nothing is recorded for a caller who is not in the
  channel. The page calls it while it has focus and is scrolled to the end.
- `looking_at : (nat64) -> ()` says the caller's page shows the channel, so
  for the next 40 seconds a message there notifies them at most 30 seconds
  later, unless they read it first. The page calls it every 30 seconds, and
  at once when it opens a channel or regains focus, while it is visible, has
  focus and had input in the last minute. Nothing is recorded for a caller
  who is not in the channel.
- `claim_name : (text) -> (text)` names the caller, replacing any name they
  had, and returns the name given: as written when nobody else holds it,
  otherwise the first free one of `name_1`, `name_2`, …, cut so that the
  name and its suffix fit 32 characters. Names are compared without regard
  to case. Refused with `a name needs at least one character`
  for blank input. A name is kept until the caller claims another.
- `channels : () -> (vec ChannelSummary) query` returns every channel, the
  main one first, then the newest first: its name, when it was created and
  when it is deleted (null for the main channel), how many members it has,
  its newest message's number, whether the caller is in it, and how many
  messages from others came in after the caller's read position there.
- `channel : (nat64) -> (opt ChannelView) query` returns one channel, or null
  for one that does not exist or no longer does: its members with when they
  joined, the newest 100 messages oldest first (`seq`, `from`, `at`,
  `text`),
  `names`, the claimed names of the members and of whoever wrote a message
  still shown, and `read_up_to`, the caller's read position, zero for none.
  Nothing announces a new message to a caller; read the channel again (the
  page reads it every three seconds).
- `notification_stats : () -> (Metrics) query` returns the notification
  library's metrics: the counts per hour and
  per funnel (`queued`, `accepted`, `received`, `opened`, `dropped`,
  `deferred`, `paused`), how often each kind of error happened each hour, the backlog
  waiting to be accepted, and the last misconfiguration it noted, which stays
  noted after a fix until Internet Identity accepts a notification. The library's recent errors, which name recipients and
  quote notifications, are not exposed.
- `notification_config : () -> (NotificationConfig) query` returns the origin
  notifications are sent for and the Internet Identity canister they go
  through, each null where unset. While either is unset, every send is
  counted and dropped.
- `http_request` serves the page (also for every path under `/c/`), its
  service worker (`/sw.js`), its web app manifest and icons, and the
  `/.well-known/` files. The page comes with the `ic_env` cookie, for every
  path, as from an asset canister: the network's root key and the canister's
  `PUBLIC_` variables. `PUBLIC_CANISTER_ID:notification_chat` names this
  canister, and `PUBLIC_II_CANISTER_ID` and `PUBLIC_II_AUTHORIZE_URL` the
  Internet Identity the page signs in with.

## What persists and what can be undone

- A channel other than the main one is deleted, with its messages and
  members, 24 hours after it was created. A message in the main channel is
  deleted 24 hours after it was sent. The canister deletes them hourly, and
  before every call that changes a channel, so a channel can be listed up to an hour past its
  `expires_at`, but never joined or written to then. Deleting a channel
  dismisses its members' notifications for it.
- A message cannot be edited or deleted. It also leaves its channel once 100
  newer ones have arrived there.
- A canister upgrade keeps the channels (members, messages, read positions),
  the names, who has arrived, and the notification library's state.
- There are no fees, tokens or transfers: no call costs the caller anything
  beyond the call itself.

## Notifications

A member is notified only where they allowed this app to notify them in
Internet Identity, on a browser registered for push, and only while the
canister is configured as `notification_config` reports. Where the page's
service worker is subscribed, it shows the notification with the writer's
avatar and a reply field, and sends a reply as the signed-in user to the
notification's channel (`send`, then `mark_read`). What became of the
notifications is in `notification_stats`.
