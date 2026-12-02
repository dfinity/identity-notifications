import Nat "mo:core/Nat";
import Notifications "../../../motoko/src/lib";
import NotificationState "../../../motoko/src/State";

/// The test app an app on 0.3 upgrades to: `NotificationState.drop03` drops
/// the stable fields the 0.3 mixin kept, and `notificationState` starts empty.
(with migration = NotificationState.drop03)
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
