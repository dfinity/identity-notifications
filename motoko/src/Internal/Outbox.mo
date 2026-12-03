import Array "mo:core/Array";
import Int "mo:core/Int";
import Iter "mo:core/Iter";
import List "mo:core/List";
import Map "mo:core/Map";
import Nat "mo:core/Nat";
import Nat64 "mo:core/Nat64";
import Order "mo:core/Order";
import Principal "mo:core/Principal";
import Set "mo:core/Set";
import Blob "mo:core/Blob";
import Text "mo:core/Text";
import Time "mo:core/Time";
import Ids "Ids";
import LaneQueue "LaneQueue";
import Pauses "Pauses";
import Metrics "Metrics";
import Types "../Types";

/// What is waiting to be sent, and what a channel may still pull.
///
/// A notification is in one of three places: in a lane by urgency while it is
/// ready to go, parked while it waits for a later attempt, or accepted, where
/// only its content remains until it expires. `entries` says which, so a
/// repeat of a key finds it in one look. Between `take` and Internet
/// Identity's answer it is out with a batch, which `inFlight` records.
/// Everything not out with a batch also has its place in `evictable`, the
/// order the capacity ceiling evicts in.
module {

  let HOUR : Nat = 3_600_000_000_000;

  public let LANES : Nat = 4;
  public let WEIGHTS : [Nat] = [8, 4, 2, 1];

  /// Where a notification is. `#nowhere` until it is first placed.
  public type Stage = { #nowhere; #waiting; #parked; #accepted };

  /// Every place it can be put, which is every stage but `#nowhere`.
  type Destination = { #waiting; #parked; #accepted };

  public type Entry = {
    id : Nat64;
    recipient : Principal;
    var lane : Nat;
    var expiresAt : Time.Time;
    var dueAt : Time.Time;
    var stage : Stage;
    /// Its one second attempt has been spent.
    var retried : Bool;
    /// A channel has told the app it showed this one, so a second channel
    /// showing it too is not a second delivery to count.
    var received : Bool;
    /// Somebody acted on the notification a channel showed.
    var opened : Bool;
    /// The app dismissed it while Internet Identity had it or was being given
    /// it. A device woken for it leaves it alone, and an answer that does not
    /// accept it deletes it.
    var dismissed : Bool;
    /// Internet Identity has, or is being given, an earlier send under this
    /// key, so a device woken for that one may still pull this content.
    hasEarlierDelivery : Bool;
    /// The hour this notification was queued in, which is the hour every step
    /// it takes afterwards is counted in.
    queuedHour : Time.Time;
    /// The funnel its app named, or none.
    funnel : ?Text;
    /// The time Internet Identity's answer said to wait for, zero for none: a
    /// retry it asked for, or the wait after it refused the application's
    /// configuration. Neither a resend nor its expiry moves the notification
    /// before it.
    var iiHoldUntil : Time.Time
  };

  /// The app's own text, held until a channel pulls it or it expires. Whether
  /// it was dismissed is on its entry.
  public type Stored = {
    title : Text;
    body : ?Text;
    /// A path on `notification_origin`, or an absolute url elsewhere.
    url : ?Text;
    metadata : ?[(Text, Types.Value)]
  };

  /// A notification the outbox took, and what made room for it without any
  /// channel having shown it, which is the caller's to count as dropped.
  public type Added = {
    id : Nat64;
    lost : [Entry]
  };

  /// Keyed by the time they come up, so the soonest is the first entry.
  type Schedule = Map.Map<(Time.Time, Nat64), Entry>;

  /// A place in the eviction order: last resort or not, lane, expiry and id.
  type EvictionKey = (Nat, Nat, Time.Time, Nat64);

  public type State = {
    /// Ordered within a lane by expiry, so the soonest to expire leads it.
    ready : LaneQueue.State<(Time.Time, Nat64), Entry>;
    parked : Schedule;
    accepted : Schedule;
    content : Map.Map<Nat64, Stored>;
    entries : Map.Map<Nat64, Entry>;
    /// Taken from its lane and not yet placed by Internet Identity's answer.
    inFlight : Set.Set<Nat64>;
    /// Waiting and parked entries no channel has shown, the least urgent lane
    /// first and the soonest to expire within it, then accepted entries and
    /// those a channel has shown, the soonest to expire first.
    evictable : Map.Map<EvictionKey, Entry>;
    /// The recipients Internet Identity refused, each paused for a while.
    pauses : Pauses.State;
    var bytes : Nat;
    var queued : Nat
  };

  public func empty() : State = {
    ready = LaneQueue.empty<(Time.Time, Nat64), Entry>(LANES);
    parked = Map.empty<(Time.Time, Nat64), Entry>();
    accepted = Map.empty<(Time.Time, Nat64), Entry>();
    content = Map.empty<Nat64, Stored>();
    entries = Map.empty<Nat64, Entry>();
    inFlight = Set.empty<Nat64>();
    evictable = Map.empty<EvictionKey, Entry>();
    pauses = Pauses.empty();
    var bytes = 0;
    var queued = 0
  };

  public func lane(urgency : ?Types.Urgency) : Nat = switch urgency {
    case (?#high) 0;
    case (null or ?#normal) 1;
    case (?#low) 2;
    case (?#veryLow) 3
  };

  /// Adds a notification, already normalized, to expire at `expiresAt`, or
  /// replaces the one its key already names. One without a key takes
  /// `keylessId`. `null` when the capacity ceiling refused it, in which case
  /// nothing was evicted and a notification it would have replaced is as it
  /// was. What was evicted to make room and no channel
  /// showed comes back as `lost`, whether Internet Identity took it or not and
  /// whether or not the app dismissed it.
  public func add(
    self : State,
    recipient : Principal,
    notification : Types.Notification,
    keylessId : Nat64,
    expiresAt : Time.Time,
    capacityBytes : Nat,
    now : Time.Time
  ) : ?Added {

    let id = switch (notification.key) {
      case (?key) Ids.keyed(recipient, key);
      case null keylessId
    };

    let content : Stored = {
      title = notification.title;
      body = notification.body;
      url = notification.url;
      metadata = notification.metadata
    };
    let size = sizeOf(content);

    // Replacing a notification frees what the old one held, so an app that
    // updates one key forever occupies one notification's worth of room.
    let oldSize = switch (self.content.get(Nat64.compare, id)) {
      case (?old) sizeOf(old);
      case null 0
    };
    let ?victims = planRoom(self, id, oldSize, size, capacityBytes) else return null;
    let lost = List.empty<Entry>();
    for (victim in victims.values()) {
      switch (self.entries.get(Nat64.compare, victim)) {
        case (?entry) if (not entry.received and not entry.opened) lost.add(entry);
        case null {}
      };
      forget(self, victim)
    };

    self.content.add(Nat64.compare, id, content);
    self.bytes += size;
    self.bytes -= oldSize;

    var hasEarlierDelivery = false;
    switch (self.entries.get(Nat64.compare, id)) {
      case (?entry) {
        // Not yet with Internet Identity, so the entry stands, parked with its
        // retry state where it was refused: what this send brings is content
        // and, unless that entry has spent its second attempt, a window of its
        // own. An entry that was refused keeps the window it was refused in, so
        // a dormant recipient costs an app one round of refusals however often
        // it repeats the key. The lane it was queued in stands either way.
        if (queued(entry.stage) and not isOutWithBatch(self, id)) {
          if (not entry.retried) {
            unfile(self, entry);
            entry.expiresAt := expiresAt;
            file(self, entry)
          };
          return ?{ id; lost = lost.toArray() }
        };
        // Out with a batch or accepted, so Internet Identity has, or is being
        // given, a notification whose content has just changed. A new send
        // with state of its own replaces that one, and the answer to the
        // earlier attempt settles nothing. A device woken for the earlier one
        // may still pull this content.
        unplace(self, id);
        hasEarlierDelivery := true
      };
      case null {}
    };

    let entry : Entry = {
      id;
      recipient;
      var lane = lane(notification.urgency);
      var expiresAt = expiresAt;
      var dueAt = now;
      var stage = #nowhere;
      var retried = false;
      var received = false;
      var opened = false;
      var dismissed = false;
      hasEarlierDelivery;
      queuedHour = now - (now % HOUR);
      funnel = notification.funnel;
      var iiHoldUntil = 0
    };
    self.entries.add(Nat64.compare, id, entry);
    place(self, entry, #waiting, now);

    ?{ id; lost = lost.toArray() }
  };

  /// Internet Identity took it: nothing more to send, and its content waits
  /// there for a pull until it expires. Like every answer to a batch, it
  /// settles nothing for an entry a resend has since replaced.
  public func settle(self : State, entry : Entry) {
    if (not isOutWithBatch(self, entry.id)) return;
    hold(self, entry)
  };

  /// Nothing left to send, and the content waits for a pull until it expires.
  func hold(self : State, entry : Entry) {
    place(self, entry, #accepted, entry.expiresAt)
  };

  /// One more attempt, later in the notification's window. Where this was
  /// that attempt, the notification is given up on, and what that comes to is
  /// the caller's to count. One the app dismissed is not tried again: Internet
  /// Identity does not have it, so it is retired, and its cancellation is no
  /// drop.
  public func park(self : State, entry : Entry, now : Time.Time) : ?Metrics.Event {
    if (not isOutWithBatch(self, entry.id)) return null;
    if (entry.dismissed) {
      retire(self, entry);
      return null
    };
    if (entry.retried) return ?giveUp(self, entry);
    entry.retried := true;
    place(self, entry, #parked, retryAt(now, entry.expiresAt));
    null
  };

  /// Internet Identity cannot reach the recipient: they are paused, and this
  /// notification is given up on, and what that comes to is the caller's to
  /// count. One the app dismissed is retired, and its cancellation is no
  /// drop. The refusal is about the recipient, so they are paused even where
  /// a resend has since replaced the notification, which then stands, unless
  /// the app resumed them while the batch was out: `isStillOut` is false.
  public func refuse(self : State, entry : Entry, now : Time.Time, isStillOut : Bool) : ?Metrics.Event {
    if (isStillOut) self.pauses.refuse(entry.recipient, now);
    if (not isOutWithBatch(self, entry.id)) return null;
    if (entry.dismissed) {
      retire(self, entry);
      return null
    };
    ?giveUp(self, entry)
  };

  /// Whether a send to `recipient` at `now` is not queued, since Internet
  /// Identity refused them recently.
  public func isPaused(self : State, recipient : Principal, now : Time.Time) : Bool = self.pauses.isPaused(recipient, now);

  /// Ends the recipient's pause.
  public func resume(self : State, recipient : Principal) = self.pauses.resume(recipient);

  /// No attempt is left, or none could be made before the notification
  /// expires. A receipt or an open is evidence a channel showed it,
  /// so Internet Identity took one of its attempts and the reply was lost: it
  /// is settled as accepted, and its content stays until it expires. Without
  /// either, it is dropped. Returns which, for the caller to count.
  func giveUp(self : State, entry : Entry) : Metrics.Event {
    if (entry.received or entry.opened) {
      hold(self, entry);
      return #accepted
    };
    forget(self, entry.id);
    #dropped
  };

  /// Internet Identity asked for this one later, or the application's
  /// configuration refused its batch. Not a refusal of the notification, so it
  /// does not spend the second attempt, and it waits until the retry time,
  /// which a resend does not move earlier. A retry at or past its expiry could
  /// not be made, so it is given up on now, and what that comes to is the
  /// caller's to count. One the app dismissed is not tried again: Internet
  /// Identity does not have it, so it is retired. Where a resend has replaced
  /// it meanwhile, the replacement waits until the retry time instead, with its
  /// own content.
  public func defer(self : State, entry : Entry, retryAfter : Time.Time) : ?Metrics.Event {
    if (not isOutWithBatch(self, entry.id)) {
      holdReplacement(self, entry.id, retryAfter);
      return null
    };
    if (entry.dismissed) {
      retire(self, entry);
      return null
    };
    if (retryAfter >= entry.expiresAt) return ?giveUp(self, entry);
    entry.iiHoldUntil := retryAfter;
    place(self, entry, #parked, retryAfter);
    null
  };

  /// Holds the notification a resend queued under `id` until `until`, which
  /// Internet Identity's answer to the one it replaced set, no earlier than it
  /// already was and no later than its expiry. Its content and window stay its
  /// own.
  func holdReplacement(self : State, id : Nat64, until : Time.Time) {
    let ?live = self.entries.get(Nat64.compare, id) else return;
    if (isOutWithBatch(self, id) or not queued(live.stage)) return;
    live.iiHoldUntil := Int.max(live.iiHoldUntil, until);
    place(self, live, #parked, Int.max(live.dueAt, Int.min(until, live.expiresAt)))
  };

  /// Nothing was enqueued; the entry goes back unchanged, or, where the app
  /// dismissed it meanwhile, is retired.
  public func requeue(self : State, entry : Entry, now : Time.Time) {
    if (not isOutWithBatch(self, entry.id)) return;
    if (entry.dismissed) return retire(self, entry);
    place(self, entry, #waiting, now)
  };

  /// When a notification that is not with Internet Identity yet is due to
  /// go: a time already passed for one waiting, its turn for one parked.
  public func pendingDueAt(self : State, id : Nat64) : ?Time.Time {
    let ?entry = self.entries.get(Nat64.compare, id) else return null;
    if (isOutWithBatch(self, id) or not queued(entry.stage)) return null;
    ?entry.dueAt
  };

  /// The time Internet Identity's answer said a notification not with it yet
  /// waits for, which a resend does not move it before.
  public func iiHoldUntil(self : State, id : Nat64) : ?Time.Time {
    let ?entry = self.entries.get(Nat64.compare, id) else return null;
    if (isOutWithBatch(self, id) or not queued(entry.stage) or entry.iiHoldUntil == 0) return null;
    ?entry.iiHoldUntil
  };

  /// Makes a notification that is not with Internet Identity yet due at
  /// `dueAt`, or at its expiry where that comes first, as it can under a hold
  /// from Internet Identity: waiting where that is not after `now`, else
  /// parked as a retry is, so the flush that wakes for parked entries sends it
  /// then, or counts it expired unsent.
  public func reschedule(self : State, id : Nat64, dueAt : Time.Time, now : Time.Time) {
    let ?entry = self.entries.get(Nat64.compare, id) else return;
    if (isOutWithBatch(self, id) or not queued(entry.stage)) return;
    let at = Int.min(dueAt, entry.expiresAt);
    if (at <= now) place(self, entry, #waiting, at) else place(self, entry, #parked, at)
  };

  /// Returns parked entries to their lanes once they are due.
  public func promote(self : State, now : Time.Time) {
    for (entry in due(self.parked, now).values()) {
      place(self, entry, #waiting, now)
    }
  };

  /// When the outbox next has something to do: now, where anything is waiting,
  /// or else the sooner of the soonest parked entry's turn and the soonest
  /// accepted entry's expiry, when its content goes. Nothing held, no answer.
  public func nextDue(self : State) : ?Time.Time {
    if (self.ready.size() > 0) return ?0;
    switch (self.parked.minEntry(), nextExpiry(self)) {
      case (?((due, _), _), ?expiry) ?Int.min(due, expiry);
      case (?((due, _), _), null) ?due;
      case (null, expiry) expiry
    }
  };

  /// When the soonest accepted notification expires, and its content goes.
  public func nextExpiry(self : State) : ?Time.Time = switch (self.accepted.minEntry()) {
    case (?((expiry, _), _)) ?expiry;
    case null null
  };

  /// Up to `count` entries out of their lanes, out with a batch until
  /// Internet Identity's answer places each one.
  public func take(self : State, count : Nat) : [Entry] {
    let batch = self.ready.take<(Time.Time, Nat64), Entry>(WEIGHTS, count, byTime);
    for (entry in batch.values()) {
      self.evictable.remove(byEviction, evictionKey(entry));
      self.inFlight.add(Nat64.compare, entry.id)
    };
    batch
  };

  /// What a batch may still be sent, and what expired before anything could
  /// carry it, which is its cohort losing one. Anything the app has since
  /// dismissed is neither: it is retired.
  public func sendable(self : State, batch : [Entry], now : Time.Time) : ([Entry], [Entry]) {
    let live = List.empty<Entry>();
    let expired = List.empty<Entry>();

    for (entry in batch.values()) {
      // A dismissal first: one the app cancelled is no drop, whether or not its
      // window has closed since.
      if (entry.dismissed) {
        retire(self, entry)
      } else if (entry.expiresAt <= now) {
        forget(self, entry.id);
        expired.add(entry)
      } else if (holds(self, entry.id)) {
        live.add(entry)
      } else {
        forget(self, entry.id)
      }
    };

    (live.toArray(), expired.toArray())
  };

  /// Drops what an expired notification was still holding. Internet Identity
  /// will not pull content it can no longer deliver.
  /// Returns what expired without any channel having shown it, which is the
  /// delivery pipeline's quietest loss and the caller's to count. One the app
  /// dismissed was not meant to be shown, and is not returned.
  public func sweep(self : State, now : Time.Time) : [Entry] {
    let expired = due(self.accepted, now);
    let lost = expired.filter<Entry>(func(entry) = not entry.received and not entry.opened and not entry.dismissed);
    for (entry in expired.values()) {
      forget(self, entry.id)
    };
    lost
  };

  /// The app says this no longer needs anyone's attention. One Internet
  /// Identity does not have, waiting or parked, is never sent, and is retired.
  /// One it has, or is being given, is marked dismissed: Internet Identity may
  /// wake a device for it, and the device that pulls it leaves it alone rather
  /// than showing it. Its content stays until it expires, or, for one out with
  /// a batch, until an answer that does not accept it retires it.
  public func dismiss(self : State, recipient : Principal, key : Text) {
    let id = Ids.keyed(recipient, key);
    let ?entry = self.entries.get(Nat64.compare, id) else return;
    entry.dismissed := true;
    if (not isOutWithBatch(self, id) and queued(entry.stage)) retire(self, entry)
  };

  /// A dismissed notification that will not be sent: deleted, unless Internet
  /// Identity has an earlier send under its key, whose devices may still pull
  /// it. Then its content stays, marked dismissed, until it expires.
  func retire(self : State, entry : Entry) {
    let ?live = self.entries.get(Nat64.compare, entry.id) else return;
    if (live.hasEarlierDelivery) hold(self, live) else forget(self, live.id)
  };

  /// Whether this is the first channel to report showing the notification.
  /// Every channel a recipient has is woken for it, so the report comes once
  /// per channel and the delivery is counted on the first. A notification past
  /// its expiry is gone, whether or not a sweep has removed it yet.
  public func markReceived(self : State, id : Nat64, now : Time.Time) : Bool {
    switch (liveEntryOf(self, id, now)) {
      case (?entry) {
        if (entry.received) return false;
        unfile(self, entry);
        entry.received := true;
        file(self, entry);
        true
      };
      case null false
    }
  };

  /// Whether this is the first time somebody acted on the notification. Not
  /// once it has expired.
  public func markOpened(self : State, id : Nat64, now : Time.Time) : Bool {
    switch (liveEntryOf(self, id, now)) {
      case (?entry) {
        if (entry.opened) return false;
        unfile(self, entry);
        entry.opened := true;
        file(self, entry);
        true
      };
      case null false
    }
  };

  /// The entry a step belongs to, so it can be counted where it came in.
  public func entryOf(self : State, id : Nat64) : ?Entry = self.entries.get(Nat64.compare, id);

  /// What a channel may pull: nothing once the notification has expired,
  /// whether or not a sweep has removed it yet.
  public func contentOf(self : State, id : Nat64, now : Time.Time) : ?Types.Content {
    let ?entry = liveEntryOf(self, id, now) else return null;
    let ?stored = self.content.get(Nat64.compare, id) else return null;
    ?{
      title = stored.title;
      body = stored.body;
      url = stored.url;
      metadata = stored.metadata;
      dismissed = entry.dismissed
    }
  };

  func liveEntryOf(self : State, id : Nat64, now : Time.Time) : ?Entry {
    let ?entry = self.entries.get(Nat64.compare, id) else return null;
    if (entry.expiresAt <= now) return null;
    ?entry
  };

  /// `false` when there is no such notification to have received.
  public func holds(self : State, id : Nat64) : Bool = switch (self.content.get(Nat64.compare, id)) {
    case (?_) true;
    case null false
  };

  /// Notifications waiting for Internet Identity to accept them.
  public func backlog(self : State) : Nat = self.queued;

  /// Whether this entry is out with a batch, so an answer to that batch is its
  /// own rather than one for an attempt a resend has since replaced.
  func isOutWithBatch(self : State, id : Nat64) : Bool = self.inFlight.contains(Nat64.compare, id);

  /// When the second attempt after a failed call is made: late enough to leave
  /// Internet Identity most of the window to recover, early enough that a
  /// five-minute notification still gets the attempt.
  func retryAt(now : Time.Time, expiresAt : Time.Time) : Time.Time {
    if (expiresAt <= now) return now;
    now + (expiresAt - now) * 2 / 3
  };

  /// Puts an entry in one of the three places and takes it out of the one it
  /// was in.
  func place(self : State, entry : Entry, stage : Destination, at : Time.Time) {
    unfile(self, entry);
    self.inFlight.remove(Nat64.compare, entry.id);
    let wasQueued = queued(entry.stage);
    entry.stage := stage;
    entry.dueAt := at;
    file(self, entry);

    if (queued(stage) and not wasQueued) self.queued += 1;
    if (wasQueued and not queued(stage)) self.queued -= 1
  };

  /// Puts an entry in the order its stage keeps, and in the eviction order,
  /// by the fields that order it. One out with a batch is in neither.
  func file(self : State, entry : Entry) {
    if (isOutWithBatch(self, entry.id)) return;
    switch (entry.stage) {
      case (#waiting) self.ready.add(entry.lane, (entry.expiresAt, entry.id), entry, byTime);
      case (#parked) self.parked.add(byTime, (entry.dueAt, entry.id), entry);
      case (#accepted) self.accepted.add(byTime, (entry.expiresAt, entry.id), entry);
      case (#nowhere) return
    };
    self.evictable.add(byEviction, evictionKey(entry), entry)
  };

  /// Takes an entry out of the order its stage keeps, and out of the eviction
  /// order, before a field that orders it changes. One out with a batch is in
  /// neither: `take` took it out of both.
  func unfile(self : State, entry : Entry) {
    if (isOutWithBatch(self, entry.id)) return;
    switch (entry.stage) {
      case (#waiting) self.ready.remove(entry.lane, (entry.expiresAt, entry.id), byTime);
      case (#parked) self.parked.remove(byTime, (entry.dueAt, entry.id));
      case (#accepted) self.accepted.remove(byTime, (entry.expiresAt, entry.id));
      case (#nowhere) return
    };
    self.evictable.remove(byEviction, evictionKey(entry))
  };

  /// Where an entry stands in the eviction order: waiting and parked ones no
  /// channel has shown by lane, the least urgent first, then by expiry; then,
  /// as the last resort, accepted ones and those a channel has shown, by
  /// expiry alone.
  func evictionKey(entry : Entry) : EvictionKey {
    let isLastResort = entry.stage == #accepted or entry.received or entry.opened;
    if (isLastResort) (1, 0, entry.expiresAt, entry.id) else (0, entry.lane, entry.expiresAt, entry.id)
  };

  /// Lower tier first, then the higher lane, which is the less urgent one,
  /// then the sooner expiry, then the id.
  func byEviction(a : EvictionKey, b : EvictionKey) : Order.Order {
    switch (Nat.compare(a.0, b.0)) {
      case (#equal) {};
      case (order) return order
    };
    switch (Nat.compare(b.1, a.1)) {
      case (#equal) {};
      case (order) return order
    };
    byTime((a.2, a.3), (b.2, b.3))
  };

  /// Takes a notification out of every place it is in, content included.
  func forget(self : State, id : Nat64) {
    unplace(self, id);
    release(self, id)
  };

  /// Takes a notification out of every place it is in, leaving its content.
  func unplace(self : State, id : Nat64) {
    switch (self.entries.get(Nat64.compare, id)) {
      case (?entry) {
        unfile(self, entry);
        if (queued(entry.stage)) self.queued -= 1;
        self.entries.remove(Nat64.compare, id)
      };
      case null {}
    };
    self.inFlight.remove(Nat64.compare, id)
  };

  /// Everything in a schedule whose time has come, soonest first.
  func due(schedule : Schedule, now : Time.Time) : [Entry] {
    let ready = List.empty<Entry>();
    label scanning for (((at, _), entry) in schedule.entries()) {
      if (at > now) break scanning;
      ready.add(entry)
    };
    ready.toArray()
  };

  func queued(stage : Stage) : Bool = stage == #waiting or stage == #parked;

  func byTime(a : (Time.Time, Nat64), b : (Time.Time, Nat64)) : Order.Order = switch (Int.compare(a.0, b.0)) {
    case (#equal) Nat64.compare(a.1, b.1);
    case (order) order
  };

  func release(self : State, id : Nat64) {
    switch (self.content.get(Nat64.compare, id)) {
      case (?content) {
        self.bytes -= sizeOf(content);
        self.content.remove(Nat64.compare, id)
      };
      case null {}
    }
  };

  /// What to evict so `size` bytes of new content fit, in place of the
  /// `oldSize` bytes `replaced` holds, without evicting `replaced` itself.
  /// Nothing is evicted here, so a send that cannot fit changes nothing.
  ///
  /// Victims come in eviction order, and only as many as the room takes:
  /// waiting and parked notifications no channel has shown first, the least
  /// urgent lane first and the soonest to expire within it; then, as a last
  /// resort, accepted ones and those a channel has shown, the soonest to
  /// expire first. A device that wakes late for one old accepted notification
  /// costs less than every device missing a new one, and accepted content is
  /// at most a day old. A batch out with Internet Identity is never evicted.
  /// `null` when evicting every candidate would still not make the room.
  func planRoom(self : State, replaced : Nat64, oldSize : Nat, size : Nat, capacityBytes : Nat) : ?[Nat64] {
    func fits(freed : Nat) : Bool = self.bytes + size <= capacityBytes + oldSize + freed;

    let victims = List.empty<Nat64>();
    var freed = 0;
    label planning for ((_, entry) in self.evictable.entries()) {
      if (fits(freed)) break planning;
      if (entry.id != replaced) {
        freed += switch (self.content.get(Nat64.compare, entry.id)) {
          case (?content) sizeOf(content);
          case null 0
        };
        victims.add(entry.id)
      }
    };

    if (fits(freed)) ?victims.toArray() else null
  };

  /// What content costs in the canister's memory, which holds its text as
  /// UTF-8.
  func sizeOf(content : Stored) : Nat = bytesOf(content.title) + (
    switch (content.body) { case (?b) bytesOf(b); case null 0 }
  ) + (
    switch (content.url) { case (?u) bytesOf(u); case null 0 }
  ) + (
    switch (content.metadata) { case (?m) sizeOfMap(m); case null 0 }
  ) + 64;

  /// What every metadata value and every map entry costs on top of what it
  /// holds, so metadata of many empty values counts for what storing it takes.
  let METADATA_OVERHEAD_BYTES : Nat = 8;

  /// The bytes a map's names and values hold, all the way down.
  func sizeOfMap(entries : [(Text, Types.Value)]) : Nat {
    var total = 0;
    for ((name, value) in entries.values()) total += METADATA_OVERHEAD_BYTES + bytesOf(name) + sizeOfValue(value);
    total
  };

  func sizeOfValue(value : Types.Value) : Nat = METADATA_OVERHEAD_BYTES + (
    switch value {
      case (#Blob(bytes)) bytes.size();
      case (#Text(text)) bytesOf(text);
      case (#Nat(nat)) natBytes(nat);
      case (#Int(int)) intBytes(int);
      case (#Array(values)) {
        var total = 0;
        for (item in values.values()) total += sizeOfValue(item);
        total
      };
      case (#Map(entries)) sizeOfMap(entries)
    }
  );

  /// The bytes of a `Nat` in little-endian, at least one, as Rust counts it.
  /// The bound squares until it passes the value, and a binary search between
  /// the last two bounds finds the count, so a large value costs a logarithmic
  /// number of big-number operations rather than one division per byte.
  public func natBytes(nat : Nat) : Nat {
    var low = 0;
    var high = 1;
    var bound = 256;
    while (nat >= bound) {
      low := high;
      high *= 2;
      bound *= bound
    };
    while (high > low + 1) {
      let middle = (low + high) / 2;
      if (nat < 256 ** middle) high := middle else low := middle
    };
    high
  };

  /// The bytes of an `Int` in two's complement, at least one, as Rust counts
  /// it: `count` bytes hold `-128 * 256 ** (count - 1)` up to one less than its
  /// magnitude, so the count is the one twice the magnitude takes as a `Nat`.
  public func intBytes(int : Int) : Nat {
    let magnitude = if (int >= 0) Int.abs(int) else Int.abs(int + 1);
    natBytes(2 * magnitude)
  };

  func bytesOf(text : Text) : Nat = text.encodeUtf8().size()
}
