import Map "mo:core/Map";
import PriorityQueue "mo:core/PriorityQueue";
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
    var misconfigured : ?{ why : Types.Misconfigured; since : Time.Time }
  };

  public func initState() : State = {
    outbox = Outbox.empty();
    pipeline = Metrics.empty();
    var batchLimit = BATCH_GUESS;
    var misconfigured = null
  };

  /// An entry of the outbox 0.3 kept.
  type Entry03 = {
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
    funnel : ?Text
  };

  /// An hour or a funnel of the metrics 0.3 kept.
  type Counts03 = {
    var queued : Nat;
    var accepted : Nat;
    var received : Nat;
    var opened : Nat;
    var dropped : Nat;
    var deferred : Nat
  };

  /// The stable fields the 0.3 mixin added to the app's actor.
  public type Fields03 = {
    outbox : {
      ready : { lanes : [PriorityQueue.PriorityQueue<Entry03>] };
      parked : Map.Map<(Int, Nat64), Entry03>;
      accepted : Map.Map<(Int, Nat64), Entry03>;
      content : Map.Map<Nat64, { title : Text; body : Text; url : ?Text }>;
      entries : Map.Map<Nat64, Entry03>;
      var counter : Nat64;
      var idSeed : Nat64;
      var bytes : Nat;
      var queued : Nat
    };
    pipeline : {
      hours : Map.Map<Int, Counts03>;
      funnels : Map.Map<Text, Counts03>
    };
    var batchLimit : Nat;
    var misconfigured : ?{
      why : { #origin; #sender; #notAuthorizedSender };
      since : Int
    };
    var seeded : Bool
  };

  /// Drops the stable fields the 0.3 mixin added to the app's actor, for the
  /// one upgrade from 0.3: the notifications still queued and the metrics so
  /// far go, and `notificationState` starts from its initializer.
  ///
  /// ```motoko
  /// (with migration = NotificationState.drop03)
  /// actor {
  ///   let notificationState = NotificationState.initState();
  ///   include Notifications<system>(notificationState, null);
  /// };
  /// ```
  ///
  /// The next upgrade finds none of these fields, so the migration comes out
  /// again before it. 0.3 does not compile with an enhanced-migration chain
  /// (M0250), so an app that sets one up with this upgrade drops the same
  /// fields in its first migration file instead: that file's input declares
  /// them with these types, and it returns
  /// `{ notificationState = NotificationState.initState() }`.
  public func drop03(_ : Fields03) : {} = {}
}
