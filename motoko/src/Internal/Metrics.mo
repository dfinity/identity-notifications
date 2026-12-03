import Array "mo:core/Array";
import Char "mo:core/Char";
import Int "mo:core/Int";
import List "mo:core/List";
import Map "mo:core/Map";
import Text "mo:core/Text";
import Time "mo:core/Time";
import Types "../Types";

/// The delivery pipeline: one bucket an hour, thirty days deep, one per funnel
/// an app has named, and the last errors.
///
/// A step is counted in the hour the notification came in rather than the hour
/// it happens, so a bucket describes one cohort and reads as a funnel. Buckets
/// carry the hour they cover, so an hour with no traffic is absent rather than
/// zero-filled.
module {

  let HOUR : Nat = 3_600_000_000_000;
  let KEEP : Nat = 720;

  /// How many errors `recentErrors` keeps.
  public let KEEP_ERRORS : Nat = 50;

  /// How much of a value, key or detail an error keeps.
  let ERROR_TEXT_LIMIT : Nat = 256;

  public type Counts = {
    var queued : Nat;
    var accepted : Nat;
    var received : Nat;
    var opened : Nat;
    var dropped : Nat;
    var deferred : Nat;
    var paused : Nat;
    /// How often each kind of error happened in the hour. A funnel keeps none.
    var errors : [(Types.ErrorKind, Nat)]
  };

  public type State = {
    hours : Map.Map<Time.Time, Counts>;
    funnels : Map.Map<Text, Counts>;
    /// Newest first.
    var recentErrors : [Types.ErrorSeen]
  };

  /// One occurrence of an error, before it is merged into the recent ones.
  public type Occurrence = {
    field : ?Text;
    value : ?Text;
    recipient : ?Principal;
    key : ?Text;
    detail : Text
  };

  /// An error about the notification for `recipient`, with nothing the app
  /// gave to show.
  public func forRecipient(recipient : Principal, detail : Text) : Occurrence = {
    field = null;
    value = null;
    recipient = ?recipient;
    key = null;
    detail
  };

  /// An error about no one notification.
  public func about(detail : Text) : Occurrence = {
    field = null;
    value = null;
    recipient = null;
    key = null;
    detail
  };

  public type Event = {
    #queued;
    #accepted;
    #received;
    #opened;
    #dropped;
    #deferred;
    #paused
  };

  public func empty() : State = {
    hours = Map.empty<Time.Time, Counts>();
    funnels = Map.empty<Text, Counts>();
    var recentErrors = []
  };

  /// The hour a notification queued at `now` belongs to, which is the hour
  /// every step it takes is counted in.
  public func hourOf(now : Time.Time) : Time.Time = now - (now % HOUR);

  /// `at` is any instant in the hour the notification came in: its own stamp,
  /// or the clock for a notification coming in now.
  public func record(self : State, at : Time.Time, event : Event, count : Nat) {
    bump(hourly(self, hourOf(at)), event, count)
  };

  /// A funnel an app has forgotten is not brought back by a notification still
  /// carrying it.
  public func recordFunnel(self : State, name : Text, event : Event, count : Nat) {
    switch (self.funnels.get(Text.compare, name)) {
      case (?counts) bump(counts, event, count);
      case null {}
    }
  };

  /// Opens a funnel's row where the app has not used this label before.
  public func openFunnel(self : State, name : Text) {
    switch (self.funnels.get(Text.compare, name)) {
      case (?_) {};
      case null self.funnels.add(Text.compare, name, fresh())
    }
  };

  /// Drops a funnel's row. What it counted goes with it.
  public func forgetFunnel(self : State, name : Text) {
    self.funnels.remove(Text.compare, name)
  };

  /// Counts an error in the hour it happens, and keeps it among the recent
  /// ones: an exact repeat, the same kind with the same value, updates the
  /// entry it already has, which becomes the newest. Returns the entry, for
  /// the app's handler.
  public func recordError(self : State, now : Time.Time, kind : Types.ErrorKind, occurrence : Occurrence) : Types.ErrorSeen {
    let counts = hourly(self, hourOf(now));
    var isCounted = false;
    counts.errors := counts.errors.map<(Types.ErrorKind, Nat), (Types.ErrorKind, Nat)>(
      func((seen, count)) {
        if (seen != kind) return (seen, count);
        isCounted := true;
        (seen, count + 1)
      }
    );
    if (not isCounted) counts.errors := counts.errors.concat([(kind, 1)]);

    let value = clippedOption(occurrence.value);
    let others = List.empty<Types.ErrorSeen>();
    var repeat : ?Types.ErrorSeen = null;
    for (seen in self.recentErrors.values()) {
      if (repeat == null and seen.kind == kind and seen.value == value) repeat := ?seen else others.add(seen)
    };
    let entry : Types.ErrorSeen = {
      kind;
      field = occurrence.field;
      value;
      recipient = occurrence.recipient;
      key = clippedOption(occurrence.key);
      detail = clipped(occurrence.detail);
      firstAt = switch repeat { case (?seen) seen.firstAt; case null now };
      lastAt = now;
      count = switch repeat { case (?seen) seen.count + 1; case null 1 }
    };

    let kept = List.empty<Types.ErrorSeen>();
    kept.add(entry);
    label keeping for (seen in others.values()) {
      if (kept.size() >= KEEP_ERRORS) break keeping;
      kept.add(seen)
    };
    self.recentErrors := kept.toArray();
    entry
  };

  public func snapshot(self : State) : [Types.Bucket] {
    self.hours.toArray().map<(Time.Time, Counts), Types.Bucket>(
      func((start, counts)) = {
        start;
        counts = read(counts);
        errors = counts.errors
      }
    )
  };

  public func funnels(self : State) : [Types.Funnel] {
    self.funnels.toArray().map<(Text, Counts), Types.Funnel>(
      func((name, counts)) = { name; counts = read(counts) }
    )
  };

  func bump(counts : Counts, event : Event, count : Nat) {
    switch event {
      case (#queued) counts.queued += count;
      case (#accepted) counts.accepted += count;
      case (#received) counts.received += count;
      case (#opened) counts.opened += count;
      case (#dropped) counts.dropped += count;
      case (#deferred) counts.deferred += count;
      case (#paused) counts.paused += count
    }
  };

  func read(counts : Counts) : Types.Counts = {
    queued = counts.queued;
    accepted = counts.accepted;
    received = counts.received;
    opened = counts.opened;
    dropped = counts.dropped;
    deferred = counts.deferred;
    paused = counts.paused
  };

  func hourly(self : State, hour : Time.Time) : Counts {
    switch (self.hours.get(Int.compare, hour)) {
      case (?counts) counts;
      case null {
        let counts = fresh();
        self.hours.add(Int.compare, hour, counts);
        prune(self);
        counts
      }
    }
  };

  func prune(self : State) {
    while (self.hours.size() > KEEP) {
      switch (self.hours.entries().next()) {
        case (?(oldest, _)) self.hours.remove(Int.compare, oldest);
        case null return
      }
    }
  };

  func fresh() : Counts = {
    var queued = 0;
    var accepted = 0;
    var received = 0;
    var opened = 0;
    var dropped = 0;
    var deferred = 0;
    var paused = 0;
    var errors = []
  };

  /// Text an error keeps: the first `ERROR_TEXT_LIMIT` characters.
  func clipped(text : Text) : Text {
    if (text.size() <= ERROR_TEXT_LIMIT) return text;
    var kept = "";
    var count = 0;
    label taking for (character in text.chars()) {
      if (count >= ERROR_TEXT_LIMIT) break taking;
      kept #= character.toText();
      count += 1
    };
    kept
  };

  func clippedOption(text : ?Text) : ?Text = switch text {
    case (?given) ?clipped(given);
    case null null
  }
}
