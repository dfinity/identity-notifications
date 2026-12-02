import Time "mo:core/Time";

/// What an app passes in and reads back. Everything else in this library is
/// internal.
module {

  /// How Internet Identity should schedule a notification against the origin's
  /// other traffic. Not a rendering hint: channels without a tray honour it too.
  public type Urgency = { #veryLow; #low; #normal; #high };

  /// What the app describes when it sends.
  ///
  /// `send` never refuses one for its fields: what does not fit is fixed, the
  /// notification goes out, and what was fixed is counted in `metrics()` as an
  /// `ErrorKind`. Lengths count Unicode scalar values (`Char`s).
  public type Notification = {
    /// At most 128 characters, longer is cut. Line breaks and tabs
    /// become spaces, and other control characters and bidi overrides are
    /// removed. An empty title goes out blank.
    title : Text;
    /// At most 1024 characters, longer is cut. Line breaks are kept;
    /// other control characters and bidi overrides are removed.
    body : ?Text;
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
    url : ?Text;
    /// What this notification is about. Sending again with the same key
    /// updates that notification rather than adding another, and it is what
    /// `dismiss` names. Derive it from data the sender cannot choose.
    key : ?Text;
    /// `null` is `#normal`.
    urgency : ?Urgency;
    /// How long this notification is worth showing, from when it is sent.
    /// `null` is Internet Identity's default retention of an hour. Less than
    /// five minutes is raised to five minutes, and more than the day it keeps
    /// one for is cut to a day.
    expiresIn : ?Time.Duration;
    /// How long to hold it before it goes out, from when it is sent: the time
    /// a recipient who is looking at the app has to read and dismiss it, so
    /// their other devices are not notified of what they saw. `dismiss`
    /// deletes it while it is held. `null` sends it at once. More than an hour
    /// is cut to an hour. The expiry still counts from the send, so a delay
    /// longer than `expiresIn` leaves nothing to send. Sending again with the
    /// same key before it goes out replaces its content at once, and it goes
    /// out at the earlier of the time it had and the new send's delay: a
    /// resend never postpones it.
    delay : ?Time.Duration;
    /// Which funnel to count this notification in, on top of the hour it was
    /// sent in. One campaign, one kind of notification: whatever the app wants
    /// to read a conversion rate for. A funnel costs a row until it is
    /// forgotten, so a label per notification is an unbounded set of
    /// one-notification funnels. At most 64 characters, longer is cut, and
    /// control characters and bidi overrides are removed; an empty name is no
    /// funnel.
    funnel : ?Text;
    /// Data for the app's own service worker, delivered with the content to the
    /// recipient's devices and never shown by Internet Identity: whatever the
    /// worker needs to render the notification its own way. An ICRC-3 map from
    /// text to `Value`; everything in it counts toward the capacity ceiling, each
    /// value and each map entry 8 bytes on top of what it holds. Metadata
    /// nested more than 8 deep is dropped, and the rest is sent.
    metadata : ?[(Text, Value)]
  };

  /// A metadata value, as ICRC-3 defines one.
  public type Value = {
    #Blob : Blob;
    #Text : Text;
    #Nat : Nat;
    #Int : Int;
    #Array : [Value];
    #Map : [(Text, Value)]
  };

  /// What a channel pulls back. The rest of a `Notification` never leaves this
  /// canister.
  public type Content = {
    title : Text;
    /// `null` where the app sent none, so a worker passes no body rather than
    /// an empty one.
    body : ?Text;
    /// Absolute: a path the app sent has `notification_origin` in front of
    /// it, as it is configured when the content is pulled.
    url : ?Text;
    /// The `metadata` of the `Notification` the app sent, for its own service
    /// worker. Never shown by Internet Identity.
    metadata : ?[(Text, Value)];
    /// The app dismissed it, so a device woken for it leaves it alone rather
    /// than showing it.
    dismissed : Bool
  };

  /// What became of a set of notifications, counted once each and attributed
  /// to where they came in rather than to when each step happened, so the
  /// stages read as one funnel: of `queued`, how many Internet Identity took,
  /// of those how many a channel showed, and of those how many were acted on.
  ///
  /// `deferred` is not a stage (Internet Identity asking to be tried later
  /// delays a notification rather than losing it), and a notification still on
  /// its way is in none of the later counts yet, so gaps in a window that has
  /// not settled are not yet losses.
  public type Counts = {
    /// Every call to `send`, including one the capacity ceiling refused.
    queued : Nat;
    accepted : Nat;
    received : Nat;
    /// Somebody acted on it: the last stage, and the only one that says the
    /// notification did its job. Counted while the notification's own window is
    /// open, which is the period the app declared it relevant for.
    opened : Nat;
    /// Given up on: never accepted before its window closed, or accepted and
    /// expired without any channel showing it.
    dropped : Nat;
    /// How often Internet Identity asked for one to come back later.
    deferred : Nat;
    /// Sends not queued because Internet Identity refused their recipient
    /// recently: counted here and nowhere else, `queued` included.
    paused : Nat
  };

  /// One hour of the delivery pipeline.
  public type Bucket = {
    /// The instant the hour begins, nanoseconds since the epoch.
    start : Time.Time;
    counts : Counts;
    /// How often each kind of error happened in this hour, the hour it
    /// happened rather than the one its notification was sent in. Only the
    /// kinds seen that hour.
    errors : [(ErrorKind, Nat)]
  };

  /// Something that stopped or changed a notification: input `send` fixed or
  /// could not use, a refusal or failure from Internet Identity, a
  /// configuration that keeps notifications in the outbox, or a notification
  /// lost without any channel showing it. Internet Identity asking for a later
  /// retry is no error; it is `Counts.deferred`.
  public type ErrorKind = {
    /// The title was empty after trimming, and went out blank.
    #titleEmpty;
    /// The title was longer than 128 characters, and was cut.
    #titleTooLong;
    /// The title held line breaks, tabs, other control characters or bidi
    /// overrides.
    #titleCharacters;
    /// The body was longer than 1024 characters, and was cut.
    #bodyTooLong;
    /// The body held control characters other than line breaks, or bidi
    /// overrides.
    #bodyCharacters;
    /// The url was no path or `https://` url, or held whitespace, control
    /// characters or bidi overrides. It was fixed, or dropped where it could
    /// not be.
    #urlInvalid;
    /// The url was longer than 2048 characters, and was dropped.
    #urlTooLong;
    /// `expiresIn` was less than five minutes, and was raised to five minutes.
    #expiryTooSoon;
    /// `expiresIn` was more than a day, and was cut to a day.
    #expiryTooFar;
    /// The funnel was empty, longer than 64 characters, or held control
    /// characters or bidi overrides.
    #funnelInvalid;
    /// The metadata nested more than 8 deep, and was dropped.
    #metadataTooDeep;
    /// The notification did not fit the capacity even after eviction, and was
    /// dropped.
    #overCapacity;
    /// The recipient was the anonymous principal, and the notification was
    /// dropped.
    #anonymousRecipient;
    /// Internet Identity knows no such recipient for this application. The
    /// notification is dropped, and the recipient paused.
    #noSuchRecipient;
    /// The recipient has no channel to deliver to. The notification is
    /// dropped, and the recipient paused.
    #noChannel;
    /// The call to Internet Identity failed; the detail has the reject code
    /// and message. The batch is tried again.
    #callFailed;
    /// Internet Identity answered with an internal error; the detail has its
    /// message. The batch is tried again.
    #internalCanisterError;
    /// The batch was larger than Internet Identity takes; the detail has its
    /// limit. Sent again in smaller batches.
    #batchTooLarge;
    /// `notification_origin` is unset or empty.
    #originUnset;
    /// `notification_sender` is unset or not a principal.
    #senderUnset;
    /// The application does not publish this canister as one of its senders.
    #notAuthorizedSender;
    /// The application at `notification_derivation_origin` does not list
    /// `notification_origin` among its alternative origins.
    #notListedFrontend;
    /// Its window closed before Internet Identity took it.
    #expiredUnsent;
    /// Internet Identity took it, and its window closed without any channel
    /// showing it.
    #expiredUnseen;
    /// Evicted to make room for a newer notification before any channel
    /// showed it.
    #evicted;
    /// `delay` was more than an hour, and was cut to an hour.
    #delayTooLong
  };

  /// One kind of error as it was last seen, and how often. Repeats of the same
  /// kind with the same value are one entry.
  ///
  /// It holds user data: the value an app passed, such as the text of a chat
  /// message given as a title, and who the notification was for.
  public type ErrorSeen = {
    kind : ErrorKind;
    /// The field of the `Notification` it is about, such as `"title"`.
    field : ?Text;
    /// The value the app gave, cut to 256 characters.
    value : ?Text;
    recipient : ?Principal;
    /// The key the app gave, cut to 256 characters.
    key : ?Text;
    /// What happened, such as "412 characters, cut to 128", or Internet
    /// Identity's message.
    detail : Text;
    firstAt : Time.Time;
    lastAt : Time.Time;
    count : Nat
  };

  /// What became of the notifications an app labelled with one funnel name.
  public type Funnel = {
    name : Text;
    counts : Counts
  };

  public type Misconfigured = {
    /// `notification_origin` is unset or unusable.
    #origin;
    /// `notification_sender` is unset or not a principal.
    #sender;
    /// The application does not publish this canister as one of its senders.
    #notAuthorizedSender;
    /// The application at `notification_derivation_origin` does not list
    /// `notification_origin` among its alternative origins.
    #notListedFrontend
  };

  /// Counts, and the funnel names the app chose. Nothing a recipient wrote or
  /// who they are, so an app whose funnel names are fit to publish can expose
  /// it as it is. The errors behind the counts are in `recentErrors()`.
  public type Metrics = {
    /// Up to 720 buckets, oldest first. Hours with no traffic are absent.
    hours : [Bucket];
    /// One per funnel an app has labelled, until it forgets it.
    funnels : [Funnel];
    /// Notifications waiting for Internet Identity to accept them.
    backlog : Nat;
    /// What keeps notifications in the outbox now, and since when.
    misconfigured : ?{ why : Misconfigured; since : Time.Time }
  }
}
