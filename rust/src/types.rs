//! What an app passes in and reads back. Everything else is internal.

use candid::{CandidType, Principal};
use minicbor::{Decode, Encode};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// How Internet Identity should schedule a notification against the origin's
/// other traffic. Not a rendering hint: channels without a tray honour it too.
#[derive(CandidType, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Urgency {
    VeryLow,
    Low,
    #[default]
    Normal,
    High,
}

/// What the app describes when it sends.
///
/// [`crate::send`] never refuses one for its fields: what does not fit is
/// fixed, the notification goes out, and what was fixed is counted in
/// [`crate::metrics`] as an [`ErrorKind`]. Lengths count Unicode scalar values
/// (`char`s).
///
/// ```
/// use identity_notifications::{Notification, Urgency};
/// use std::time::Duration;
///
/// let notification = Notification {
///     title: "New message".into(),
///     body: Some("See you at six".into()),
///     url: Some("/chats/alice".into()),
///     key: Some("chat-alice".into()),
///     urgency: Some(Urgency::High),
///     expires_in: Some(Duration::from_secs(15 * 60)),
///     ..Default::default()
/// };
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Notification {
    /// At most 128 characters, longer is cut. Line breaks and tabs
    /// become spaces, and other control characters and bidi overrides are
    /// removed. An empty title goes out blank.
    pub title: String,
    /// At most 1024 characters, longer is cut. Line breaks are kept;
    /// other control characters and bidi overrides are removed.
    pub body: Option<String>,
    /// Where acting on it takes them: a path on this frontend, such as
    /// `/chats/7`, which a device gets with `notification_origin` in front of
    /// it, or an absolute `https://` url, such as one on another frontend of
    /// the same derivation origin, which Internet Identity checks when the
    /// notification is tapped. An absolute url on `notification_origin` is
    /// kept as its path, and `chats/7` is read as `/chats/7`. Spaces and
    /// characters that are not ASCII are percent-encoded, and control
    /// characters and bidi overrides removed. Any other scheme,
    /// `//host`, or a url past 2048 characters is dropped, so a tap opens the
    /// app's root.
    pub url: Option<String>,
    /// What this notification is about. Sending again with the same key
    /// updates that notification rather than adding another, and it is what
    /// [`crate::dismiss`] names. Derive it from data the sender cannot choose.
    pub key: Option<String>,
    /// `None` is [`Urgency::Normal`].
    pub urgency: Option<Urgency>,
    /// How long this notification is worth showing, from when it is sent.
    /// `None` is Internet Identity's default retention of an hour. Less than
    /// five minutes is raised to five minutes, and more than the day it keeps
    /// one for is cut to a day.
    pub expires_in: Option<Duration>,
    /// How long to hold it before it goes out, from when it is sent: the time
    /// a recipient who is looking at the app has to read and dismiss it, so
    /// their other devices are not notified of what they saw. [`crate::dismiss`]
    /// deletes it while it is held. `None` sends it at once. More than an hour
    /// is cut to an hour. The expiry still counts from the send, so a delay
    /// longer than `expires_in` leaves nothing to send. Sending again with the
    /// same key before it goes out replaces its content at once, and it goes
    /// out at the earlier of the time it had and the new send's delay: a
    /// resend never postpones it.
    pub delay: Option<Duration>,
    /// Which funnel to count this notification in, on top of the hour it was
    /// sent in. One campaign, one kind of notification: whatever the app wants
    /// to read a conversion rate for. A funnel costs a row until it is
    /// forgotten, so a label per notification is an unbounded set of
    /// one-notification funnels. At most 64 characters, longer is cut, and
    /// control characters and bidi overrides are removed; an empty name is no
    /// funnel.
    pub funnel: Option<String>,
    /// Data for the app's own service worker, delivered with the content to the
    /// recipient's devices and never shown by Internet Identity: whatever the
    /// worker needs to render the notification its own way. An ICRC-3 map from
    /// text to [`Value`]; everything in it counts toward the capacity ceiling, each
    /// value and each map entry 8 bytes on top of what it holds. Metadata
    /// nested more than 8 deep is dropped, and the rest is sent.
    pub metadata: Option<Vec<(String, Value)>>,
}

/// A metadata value, as ICRC-3 defines one.
#[derive(CandidType, Serialize, Deserialize, Encode, Decode, Clone, Debug, PartialEq, Eq)]
pub enum Value {
    #[n(0)]
    Blob(#[cbor(n(0), with = "minicbor::bytes")] Vec<u8>),
    #[n(1)]
    Text(#[n(0)] String),
    #[n(2)]
    Nat(#[cbor(n(0), with = "crate::internal::codec::nat")] candid::Nat),
    #[n(3)]
    Int(#[cbor(n(0), with = "crate::internal::codec::int")] candid::Int),
    #[n(4)]
    Array(#[n(0)] Vec<Value>),
    #[n(5)]
    Map(#[n(0)] Vec<(String, Value)>),
}

/// What a channel pulls back. The rest of a [`Notification`] never leaves this
/// canister.
#[derive(CandidType, Serialize, Deserialize, Encode, Decode, Clone, Debug, PartialEq, Eq)]
pub struct Content {
    #[n(0)]
    pub title: String,
    /// `None` where the app sent none, so a worker passes no body rather than
    /// an empty one.
    #[n(1)]
    pub body: Option<String>,
    /// Absolute: a path the app sent has `notification_origin` in front of it,
    /// as it is configured when the content is pulled.
    #[n(2)]
    pub url: Option<String>,
    /// The [`Notification::metadata`] the app sent, for its own service
    /// worker. Never shown by Internet Identity.
    #[n(3)]
    pub metadata: Option<Vec<(String, Value)>>,
    /// The app dismissed it, so a device woken for it leaves it alone rather
    /// than showing it.
    #[n(4)]
    pub dismissed: bool,
}

/// What became of a set of notifications, counted once each and attributed to
/// where they came in rather than to when each step happened, so the three
/// stages read as one funnel: of `queued`, how many Internet Identity took, of
/// those how many a channel showed, and of those how many were acted on.
///
/// `deferred` is not a stage (Internet Identity asking to be tried later
/// delays a notification rather than losing it), and a notification still on
/// its way is in none of the later counts yet, so gaps in a window that has not
/// settled are not yet losses.
#[derive(
    CandidType, Serialize, Deserialize, Encode, Decode, Clone, Debug, Default, PartialEq, Eq,
)]
pub struct Counts {
    /// Every call to [`crate::send`], including one the capacity ceiling
    /// refused.
    #[n(0)]
    pub queued: u64,
    #[n(1)]
    pub accepted: u64,
    #[n(2)]
    pub received: u64,
    /// Somebody acted on it: the last stage, and the only one that says the
    /// notification did its job. Counted while the notification's own window is
    /// open, which is the period the app declared it relevant for.
    #[n(3)]
    pub opened: u64,
    /// Given up on: never accepted before its window closed, or accepted and
    /// expired without any channel showing it.
    #[n(4)]
    pub dropped: u64,
    /// How often Internet Identity asked for one to come back later.
    #[n(5)]
    pub deferred: u64,
    /// Sends not queued because Internet Identity refused their recipient
    /// recently: counted here and nowhere else, `queued` included.
    #[n(6)]
    pub paused: u64,
}

/// One hour of the delivery pipeline.
#[derive(
    CandidType, Serialize, Deserialize, Encode, Decode, Clone, Debug, Default, PartialEq, Eq,
)]
pub struct Bucket {
    /// The instant the hour begins, nanoseconds since the epoch.
    #[n(0)]
    pub start: u64,
    #[n(1)]
    pub counts: Counts,
    /// How often each kind of error happened in this hour, the hour it
    /// happened rather than the one its notification was sent in. Only the
    /// kinds seen that hour.
    #[n(2)]
    pub errors: Vec<(ErrorKind, u64)>,
}

/// Something that stopped or changed a notification: input [`crate::send`]
/// fixed or could not use, a refusal or failure from Internet Identity, a
/// configuration that keeps notifications in the outbox, or a notification
/// lost without any channel showing it. Internet Identity asking for a later
/// retry is no error; it is [`Counts::deferred`].
#[derive(CandidType, Serialize, Deserialize, Encode, Decode, Clone, Copy, Debug, PartialEq, Eq)]
#[cbor(index_only)]
pub enum ErrorKind {
    /// The title was empty after trimming, and went out blank.
    #[n(0)]
    TitleEmpty,
    /// The title was longer than 128 characters, and was cut.
    #[n(1)]
    TitleTooLong,
    /// The title held line breaks, tabs, other control characters or bidi
    /// overrides.
    #[n(2)]
    TitleCharacters,
    /// The body was longer than 1024 characters, and was cut.
    #[n(3)]
    BodyTooLong,
    /// The body held control characters other than line breaks, or bidi
    /// overrides.
    #[n(4)]
    BodyCharacters,
    /// The url was no path or `https://` url, or held whitespace, control
    /// characters or bidi overrides. It was fixed, or dropped where it could
    /// not be.
    #[n(5)]
    UrlInvalid,
    /// The url was longer than 2048 characters, and was dropped.
    #[n(6)]
    UrlTooLong,
    /// `expires_in` was less than five minutes, and was raised to five
    /// minutes.
    #[n(7)]
    ExpiryTooSoon,
    /// `expires_in` was more than a day, and was cut to a day.
    #[n(8)]
    ExpiryTooFar,
    /// The funnel was empty, longer than 64 characters, or held control
    /// characters or bidi overrides.
    #[n(9)]
    FunnelInvalid,
    /// The metadata nested more than 8 deep, and was dropped.
    #[n(10)]
    MetadataTooDeep,
    /// The notification did not fit the capacity even after eviction, and was
    /// dropped.
    #[n(11)]
    OverCapacity,
    /// The recipient was the anonymous principal, and the notification was
    /// dropped.
    #[n(12)]
    AnonymousRecipient,
    /// Internet Identity knows no such recipient for this application. The
    /// notification is dropped, and the recipient paused.
    #[n(13)]
    NoSuchRecipient,
    /// The recipient has no channel to deliver to. The notification is
    /// dropped, and the recipient paused.
    #[n(14)]
    NoChannel,
    /// The call to Internet Identity failed; the detail has the reject code
    /// and message. The batch is tried again.
    #[n(15)]
    CallFailed,
    /// Internet Identity answered with an internal error; the detail has its
    /// message. The batch is tried again.
    #[n(16)]
    InternalCanisterError,
    /// The batch was larger than Internet Identity takes; the detail has its
    /// limit. Sent again in smaller batches.
    #[n(17)]
    BatchTooLarge,
    /// `notification_origin` is unset or empty.
    #[n(18)]
    OriginUnset,
    /// `notification_sender` is unset or not a principal.
    #[n(19)]
    SenderUnset,
    /// The application does not publish this canister as one of its senders.
    #[n(20)]
    NotAuthorizedSender,
    /// The application at `notification_derivation_origin` does not list
    /// `notification_origin` among its alternative origins.
    #[n(21)]
    NotListedFrontend,
    /// Its window closed before Internet Identity took it.
    #[n(22)]
    ExpiredUnsent,
    /// Internet Identity took it, and its window closed without any channel
    /// showing it.
    #[n(23)]
    ExpiredUnseen,
    /// Evicted to make room for a newer notification before any channel
    /// showed it.
    #[n(24)]
    Evicted,
    /// `delay` was more than an hour, and was cut to an hour.
    #[n(25)]
    DelayTooLong,
}

/// One kind of error as it was last seen, and how often. Repeats of the same
/// kind with the same value are one entry.
///
/// It holds user data: the value an app passed, such as the text of a chat
/// message given as a title, and who the notification was for.
#[derive(CandidType, Serialize, Deserialize, Encode, Decode, Clone, Debug, PartialEq, Eq)]
pub struct ErrorSeen {
    #[n(0)]
    pub kind: ErrorKind,
    /// The field of the [`Notification`] it is about, such as `"title"`.
    #[n(1)]
    pub field: Option<String>,
    /// The value the app gave, cut to 256 characters.
    #[n(2)]
    pub value: Option<String>,
    #[cbor(n(3), with = "crate::internal::codec::principal_option")]
    pub recipient: Option<Principal>,
    /// The key the app gave, cut to 256 characters.
    #[n(4)]
    pub key: Option<String>,
    /// What happened, such as "412 characters, cut to 128", or Internet
    /// Identity's message.
    #[n(5)]
    pub detail: String,
    #[n(6)]
    pub first_at: u64,
    #[n(7)]
    pub last_at: u64,
    #[n(8)]
    pub count: u64,
}

/// What became of the notifications an app labelled with one funnel name.
#[derive(
    CandidType, Serialize, Deserialize, Encode, Decode, Clone, Debug, Default, PartialEq, Eq,
)]
pub struct Funnel {
    #[n(0)]
    pub name: String,
    #[n(1)]
    pub counts: Counts,
}

#[derive(CandidType, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Misconfigured {
    /// `notification_origin` is unset or empty.
    Origin,
    /// `notification_sender` is unset or not a principal.
    Sender,
    /// The application does not publish this canister as one of its senders.
    NotAuthorizedSender,
    /// The application at `notification_derivation_origin` does not list
    /// `notification_origin` among its alternative origins.
    NotListedFrontend,
}

#[derive(CandidType, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct MisconfiguredSince {
    pub why: Misconfigured,
    pub since: u64,
}

/// Counts, and the funnel names the app chose. Nothing a recipient wrote or
/// who they are, so an app whose funnel names are fit to publish can expose it
/// as it is. The errors behind the counts are in [`crate::recent_errors`].
#[derive(CandidType, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Metrics {
    /// Up to 720 buckets, oldest first. Hours with no traffic are absent.
    pub hours: Vec<Bucket>,
    /// One per funnel an app has labelled, until it forgets it.
    pub funnels: Vec<Funnel>,
    /// Notifications waiting for Internet Identity to accept them.
    pub backlog: u64,
    /// What keeps notifications in the outbox now, and since when.
    pub misconfigured: Option<MisconfiguredSince>,
}

/// Internet Identity scopes notification ids to `(origin, recipient)`.
pub type NotificationId = u64;

/// Who a pull is for, as Internet Identity signed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SenderInfo {
    pub origin: String,
    pub account: Principal,
}
