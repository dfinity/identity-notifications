import Array "mo:core/Array";
import Int "mo:core/Int";
import Map "mo:core/Map";
import Nat "mo:core/Nat";
import Nat32 "mo:core/Nat32";
import Nat64 "mo:core/Nat64";
import Time "mo:core/Time";
import II "II";
import Metrics "Metrics";
import Outbox "Outbox";
import Types "../Types";

/// What a flush decides, with no `await` in sight: the async shell builds a
/// batch, makes the call, and hands the answer back here.
module {

  /// How long a batch the application's configuration refused waits before it
  /// is tried again. Only its operator can fix that, so a call every coalesce
  /// window would spend cycles on the same answer until they do.
  public let MISCONFIGURED_RETRY : Nat = 60_000_000_000;

  public type Outcome = {
    /// The application does not publish this canister as one of its senders.
    #notAuthorized;
    /// The application at the derivation origin does not list the frontend
    /// among its alternative origins.
    #frontendNotListed;
    /// The batch was too large, and nothing in it was enqueued.
    #tooMany : Nat;
    /// Sent, with whatever Internet Identity would not take.
    #answered : [II.NotAccepted];
    /// The call itself failed, with the reject code and message.
    #callFailed : Text;
    /// Internet Identity answered with an internal error, and its message.
    #internalError : Text
  };

  /// Records an error, for `apply` to report what it sees.
  public type OnError = (Types.ErrorKind, Metrics.Occurrence) -> ();

  public func arg(
    origin : Text,
    derivationOrigin : ?Text,
    batch : [Outbox.Entry]
  ) : II.SendNotificationArg = {
    origin;
    derivation_origin = derivationOrigin;
    notifications = batch.map<Outbox.Entry, II.Notification>(
      func(entry) = {
        id = entry.id;
        recipient = entry.recipient;
        expires_at = ?Int.abs(entry.expiresAt).toNat64();
        urgency = ?urgencyOf(entry.lane)
      }
    )
  };

  /// Applies an outcome to the batch that produced it. `isOut` says whether a
  /// recipient of the batch is still one a refusal pauses: the app resumed
  /// none of them since it went out.
  public func apply(
    outbox : Outbox.State,
    pipeline : Metrics.State,
    batch : [Outbox.Entry],
    outcome : Outcome,
    now : Time.Time,
    onError : OnError,
    isOut : Principal -> Bool
  ) {
    switch outcome {
      case (#answered(notAccepted)) {
        let refused = Map.empty<Nat64, II.NotAcceptedReason>();
        for (entry in notAccepted.values()) {
          refused.add(Nat64.compare, entry.id, entry.reason)
        };

        for (entry in batch.values()) {
          switch (refused.get(Nat64.compare, entry.id)) {
            case null {
              count(pipeline, entry, #accepted);
              outbox.resume(entry.recipient);
              outbox.settle(entry)
            };
            case (?#Deferred { retry_after }) {
              count(pipeline, entry, #deferred);
              let given = outbox.defer(entry, retry_after.toNat());
              if (given == ?#dropped) onError(#expiredUnsent, Metrics.forRecipient(entry.recipient, "a retry was asked for at or past its expiry"));
              countSome(pipeline, entry, given)
            };
            // No such recipient, or no channel: the recipient is paused and
            // the notification dropped. A send after the pause tests them
            // again.
            case (?#NoSuchRecipient) {
              onError(#noSuchRecipient, Metrics.forRecipient(entry.recipient, "refused: no such recipient"));
              countSome(pipeline, entry, outbox.refuse(entry, now, isOut(entry.recipient)))
            };
            case (?#NoChannel) {
              onError(#noChannel, Metrics.forRecipient(entry.recipient, "refused: no channel"));
              countSome(pipeline, entry, outbox.refuse(entry, now, isOut(entry.recipient)))
            }
          }
        }
      };

      // A call that failed as a whole: counted once, and every notification in
      // it gets its later attempt, or is given up on where it has had it.
      case (#callFailed(detail) or #internalError(detail)) {
        let kind : Types.ErrorKind = switch outcome {
          case (#internalError(_)) #internalCanisterError;
          case _ #callFailed
        };
        onError(kind, Metrics.about(detail));
        for (entry in batch.values()) {
          countSome(pipeline, entry, outbox.park(entry, now))
        }
      };

      case (#tooMany(limit)) {
        onError(#batchTooLarge, Metrics.about(batch.size().toText() # " sent, Internet Identity takes " # limit.toText()));
        for (entry in batch.values()) {
          outbox.requeue(entry, now)
        }
      };

      // Nothing was enqueued, and nothing will be until the application's
      // configuration changes: later, without spending the second attempt.
      case (#notAuthorized or #frontendNotListed) {
        for (entry in batch.values()) {
          let given = outbox.defer(entry, now + MISCONFIGURED_RETRY);
          if (given == ?#dropped) onError(#expiredUnsent, Metrics.forRecipient(entry.recipient, "a retry was asked for at or past its expiry"));
          countSome(pipeline, entry, given)
        }
      }
    }
  };

  /// Whether Internet Identity accepted any notification of the batch, which is
  /// what confirms the application's configuration. It answers with every
  /// entry deferred while it is still fetching the application's sender list,
  /// which confirms nothing.
  public func hasAccepted(batch : [Outbox.Entry], notAccepted : [II.NotAccepted]) : Bool {
    batch.any(
      func(entry : Outbox.Entry) : Bool = not notAccepted.any(
        func(refused : II.NotAccepted) : Bool = refused.id == entry.id
      )
    )
  };

  /// What Internet Identity's answer to a send means for the batch.
  public func outcomeOf(
    result : {
      #Ok : II.SendNotificationResponse;
      #Err : II.SendNotificationError
    }
  ) : Outcome = switch result {
    case (#Ok(response)) #answered(response.not_accepted);
    case (#Err(#TooManyNotifications { limit })) #tooMany(limit.toNat());
    case (#Err(#NoSuchSender)) #notAuthorized;
    case (#Err(#NoSuchFrontend)) #frontendNotListed;
    case (#Err(#InternalCanisterError(message))) #internalError(message)
  };

  func urgencyOf(lane : Nat) : { #VeryLow; #Low; #Normal; #High } = switch lane {
    case 0 #High;
    case 1 #Normal;
    case 2 #Low;
    case _ #VeryLow
  };

  func countSome(pipeline : Metrics.State, entry : Outbox.Entry, event : ?Metrics.Event) {
    switch event {
      case (?step) count(pipeline, entry, step);
      case null {}
    }
  };

  /// A step counts in the hour its notification came in, and in the funnel its
  /// app named.
  public func count(pipeline : Metrics.State, entry : Outbox.Entry, event : Metrics.Event) {
    pipeline.record(entry.queuedHour, event, 1);
    switch (entry.funnel) {
      case (?name) pipeline.recordFunnel(name, event, 1);
      case null {}
    }
  }
}
