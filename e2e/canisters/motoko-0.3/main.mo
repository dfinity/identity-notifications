import Nat "mo:core/Nat";
import Notifications "mo:identity-notifications";

/// The test app as it was on the published 0.3.2, whose mixin keeps its state
/// as stable fields of this actor: what the upgrade to `../motoko/from03.mo`
/// starts from.
actor {

  include Notifications<system>();

  public func send(to : Principal, key : Text, title : Text, body : ?Text) : async () {
    notifications.send<system>(
      to,
      {
        title;
        body = switch body { case (?text) text; case null "" };
        url = ?"/inbox";
        key = ?key;
        urgency = null;
        expiresAt = null;
        funnel = null
      }
    )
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
        case (?{ why = #notAuthorizedSender }) ?"not_authorized_sender"
      }
    }
  }
}
