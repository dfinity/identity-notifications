import Time "mo:core/Time";
import Metrics "Internal/Metrics";
import Outbox "Internal/Outbox";
import Types "Types";

/// The library's stable state, which the app declares, initialises with
/// `initState()` in its migration chain, and passes to the mixin.
///
/// A mixin holds no stable state: the actor owns it, and with it every
/// migration of it. A compatible change to `State` needs nothing from the app.
/// An incompatible one ships as a frozen module of this package, with the old
/// and new types inline and a `migrate(old) : new`, which one file in the
/// app's migration chain calls.
module {

  /// What Internet Identity accepts in one call, until `TooManyNotifications`
  /// says otherwise.
  let BATCH_GUESS : Nat = 1_000;

  public type State = {
    /// What is waiting to be sent, and what a channel may still pull.
    outbox : Outbox.State;
    /// The delivery pipeline, by hour and by funnel.
    pipeline : Metrics.State;
    /// What Internet Identity accepts in one call.
    var batchLimit : Nat;
    /// Why sending is stopped, and since when.
    var misconfigured : ?{ why : Types.Misconfigured; since : Time.Time };
    /// Whether the outbox has taken its random id offset.
    var seeded : Bool
  };

  public func initState() : State = {
    outbox = Outbox.empty();
    pipeline = Metrics.empty();
    var batchLimit = BATCH_GUESS;
    var misconfigured = null;
    var seeded = false
  }
}
