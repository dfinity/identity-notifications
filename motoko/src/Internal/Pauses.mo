import Int "mo:core/Int";
import Map "mo:core/Map";
import Nat "mo:core/Nat";
import Order "mo:core/Order";
import Principal "mo:core/Principal";
import Time "mo:core/Time";

/// Recipients Internet Identity refused, and until when a send to each is not
/// queued. Each pause is kept twice: by recipient, and by when it ends, so the
/// pause that ends soonest is found without a scan, for eviction once the map
/// is full.
module {

  /// How long the first refusal pauses a recipient.
  public let FIRST_PAUSE : Nat = 600_000_000_000;

  /// How long a recipient has been refused before their pause doubles again:
  /// a recipient refused for a month reaches `LONGEST_PAUSE`.
  public let PAUSE_DOUBLING : Nat = 345_600_000_000_000;

  /// The longest a pause lasts.
  public let LONGEST_PAUSE : Nat = 86_400_000_000_000;

  /// The most recipients paused at once. Past it, the pause that ends soonest
  /// makes room.
  public let MAX_PAUSES : Nat = 1_000_000;

  public type Pause = {
    /// The first refusal since the recipient was last reached.
    firstRefusedAt : Time.Time;
    /// When a send to them is queued again, and tests whether they can be
    /// reached.
    endsAt : Time.Time
  };

  public type State = {
    byRecipient : Map.Map<Principal, Pause>;
    byEnd : Map.Map<(Time.Time, Principal), ()>
  };

  public func empty() : State = {
    byRecipient = Map.empty<Principal, Pause>();
    byEnd = Map.empty<(Time.Time, Principal), ()>()
  };

  /// How long a refusal at `now` pauses a recipient first refused at
  /// `firstRefusedAt`: `FIRST_PAUSE`, doubled for every `PAUSE_DOUBLING` since,
  /// and at most `LONGEST_PAUSE`.
  public func pauseLength(firstRefusedAt : Time.Time, now : Time.Time) : Nat {
    let elapsed : Nat = if (now > firstRefusedAt) (now - firstRefusedAt).toNat() else 0;
    var pause = FIRST_PAUSE;
    var doublings = elapsed / PAUSE_DOUBLING;
    while (doublings > 0 and pause < LONGEST_PAUSE) {
      pause *= 2;
      doublings -= 1
    };
    Nat.min(pause, LONGEST_PAUSE)
  };

  /// The recipient's pause, ended or not.
  public func get(self : State, recipient : Principal) : ?Pause = self.byRecipient.get(Principal.compare, recipient);

  /// Whether a send to the recipient at `now` is not queued.
  public func isPaused(self : State, recipient : Principal, now : Time.Time) : Bool = switch (get(self, recipient)) {
    case (?pause) now < pause.endsAt;
    case null false
  };

  /// Internet Identity refused the recipient at `now`: paused for
  /// `pauseLength` since their first refusal. A new recipient past
  /// `MAX_PAUSES` takes the place of the pause that ends soonest.
  public func refuse(self : State, recipient : Principal, now : Time.Time) = refuseWithin(self, recipient, now, MAX_PAUSES);

  /// `refuse`, with room for `capacity` recipients, which a test sets low.
  public func refuseWithin(self : State, recipient : Principal, now : Time.Time, capacity : Nat) {
    let previous = get(self, recipient);
    switch previous {
      case (?pause) self.byEnd.remove(byEnd, (pause.endsAt, recipient));
      case null if (self.byRecipient.size() >= capacity) evictSoonest(self)
    };
    let firstRefusedAt = switch previous {
      case (?pause) pause.firstRefusedAt;
      case null now
    };
    let pause = {
      firstRefusedAt;
      endsAt = now + pauseLength(firstRefusedAt, now)
    };
    self.byRecipient.add(Principal.compare, recipient, pause);
    self.byEnd.add(byEnd, (pause.endsAt, recipient), ())
  };

  /// The recipient was reached, or the app says they can be: no pause.
  public func resume(self : State, recipient : Principal) {
    switch (self.byRecipient.take(Principal.compare, recipient)) {
      case (?pause) self.byEnd.remove(byEnd, (pause.endsAt, recipient));
      case null {}
    }
  };

  /// How many recipients are paused, ended pauses included.
  public func size(self : State) : Nat = self.byRecipient.size();

  func evictSoonest(self : State) {
    switch (self.byEnd.minEntry()) {
      case (?((_, recipient), _)) resume(self, recipient);
      case null {}
    }
  };

  func byEnd(a : (Time.Time, Principal), b : (Time.Time, Principal)) : Order.Order {
    switch (Int.compare(a.0, b.0)) {
      case (#equal) Principal.compare(a.1, b.1);
      case order order
    }
  }
}
