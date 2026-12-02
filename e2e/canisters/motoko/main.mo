import List "mo:core/List";
import Nat "mo:core/Nat";
import Nat64 "mo:core/Nat64";
import Runtime "mo:core/Runtime";
import Text "mo:core/Text";
import Notifications "../../../motoko/src/lib";
import NotificationState "../../../motoko/src/State";
import Types "../../../motoko/src/Types";

/// The smallest app that sends through the Motoko library: what the
/// end-to-end tests call, and nothing else. `../app.did` is its interface,
/// shared with the Rust app.
actor {

  let notificationState = NotificationState.initState();
  transient let reportsSeen = List.empty<{ kind : Text; value : ?Text }>();

  /// Keeps each error the library reports, and traps on one whose value
  /// starts with `trap`, as a faulty handler would.
  func keepReport(seen : Types.ErrorSeen) {
    switch (seen.value) {
      case (?value) if (value.startsWith(#text "trap")) Runtime.trap("the handler trapped");
      case _ {}
    };
    reportsSeen.add({ kind = debug_show (seen.kind); value = seen.value })
  };

  include Notifications<system>(notificationState, ?keepReport);

  public query func handled() : async [{ kind : Text; value : ?Text }] {
    reportsSeen.toArray()
  };

  public func send(to : Principal, key : Text, title : Text, body : ?Text) : async () {
    notifications.send<system>(
      to,
      {
        title;
        body;
        url = ?"/inbox";
        key = ?key;
        urgency = null;
        expiresIn = null;
        delay = null;
        funnel = null;
        metadata = null
      }
    )
  };

  public func send_held(to : Principal, key : Text, title : Text, delaySeconds : Nat64) : async () {
    notifications.send<system>(
      to,
      {
        title;
        body = null;
        url = ?"/inbox";
        key = ?key;
        urgency = null;
        expiresIn = null;
        delay = ?#seconds(delaySeconds.toNat());
        funnel = null;
        metadata = null
      }
    )
  };

  public func resume(to : Principal) : async () {
    notifications.resume(to)
  };

  public func dismiss(to : Principal, key : Text) : async () {
    notifications.dismiss(to, key)
  };

  public query func status() : async {
    backlog : Nat64;
    misconfigured : ?Text;
    paused : Nat64
  } {
    let metrics = notifications.metrics();
    var paused = 0;
    for (bucket in metrics.hours.values()) paused += bucket.counts.paused;
    {
      paused = paused.toNat64();
      backlog = metrics.backlog.toNat64();
      misconfigured = switch (metrics.misconfigured) {
        case null null;
        case (?{ why = #origin }) ?"origin";
        case (?{ why = #sender }) ?"sender";
        case (?{ why = #notAuthorizedSender }) ?"not_authorized_sender";
        case (?{ why = #notListedFrontend }) ?"not_listed_frontend"
      }
    }
  }
}
