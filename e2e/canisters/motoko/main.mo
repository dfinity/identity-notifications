import Nat "mo:core/Nat";
import Notifications "../../../motoko/src/lib";
import NotificationState "../../../motoko/src/State";

/// The smallest app that sends through the Motoko library: what the
/// end-to-end tests call, and nothing else. `../app.did` is its interface,
/// shared with the Rust app.
actor {

  let notificationState = NotificationState.initState();
  include Notifications<system>(notificationState, null);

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

  public func dismiss(to : Principal, key : Text) : async () {
    notifications.dismiss(to, key)
  };

  public query func status() : async {
    backlog : Nat64;
    misconfigured : ?Text
  } {
    let metrics = notifications.metrics();
    {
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
