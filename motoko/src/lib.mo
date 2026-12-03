import Int "mo:core/Int";
import Nat "mo:core/Nat";
import Nat64 "mo:core/Nat64";
import Principal "mo:core/Principal";
import Time "mo:core/Time";
import Timer "mo:core/Timer";
import CallerInfo "Internal/CallerInfo";
import Config "Internal/Config";
import Flush "Internal/Flush";
import II "Internal/II";
import Ids "Internal/Ids";
import Metrics "Internal/Metrics";
import Outbox "Internal/Outbox";
import State "State";
import Types "Types";

/// Notify Internet Identity users from a Motoko canister.
///
/// ```motoko
/// actor {
///   // Initialised by the app's migration chain with `NotificationState.initState()`.
///   let notificationState : NotificationState.State;
///   include Notifications<system>(notificationState);
///
///   public shared ({ caller }) func sendMessage(to : Principal, text : Text) : async () {
///     notifications.send(to, {
///       title = "New message"; body = text; url = null;
///       key = ?("chat-" # Principal.toText(caller));
///       urgency = null; expiresAt = null; funnel = null; metadata = null;
///     });
///   };
/// };
/// ```
///
/// Configured by environment variables: `notification_sender`,
/// `notification_origin`, and optionally `notification_derivation_origin` and
/// `notification_capacity_mb`.
///
/// The app owns the library's stable state, `state`, and its migrations; every
/// binding here is transient.
mixin<system>(state : State.State) {

  // Transient, so an upgraded canister takes the values this version carries.
  // Stable ones would keep whatever the version that installed it stored.

  /// How long sends accumulate before one call carries them. Urgency decides
  /// which lane drains first, not call timing, so everything waits for it.
  transient let COALESCE : Nat = 2_000_000_000;

  /// Internet Identity's own default, mirrored so the outbox orders and
  /// expires notifications by the window they actually have.
  transient let II_DEFAULT_RETENTION : Int = 3_600_000_000_000;

  /// Read again on an upgrade, so a canister takes the environment it came
  /// back with.
  transient let configured = Config.read<system>();

  /// The id the next notification without a key gets. It starts at the time
  /// the canister starts, which is past every id an earlier install or version
  /// handed out unless it sent more than one per nanosecond.
  transient var nextUnkeyedId : Nat64 = Ids.keyless(Int.abs(Time.now()).toNat64());

  /// The wake-up that is set, and when it fires, so a nearer one can take its
  /// place. Transient because a timer does not survive an upgrade: a canister
  /// that came back believing one was armed would never arm another.
  transient var armed : ?(Timer.TimerId, Time.Time) = null;
  transient var flushing : Bool = false;
  transient var senderOverride : ?Principal = null;

  transient let notifications = object {

    /// Sends a notification, or updates the one this recipient's `key` already
    /// names. Never traps, never awaits: a notification is an aside to
    /// whatever the app was actually doing.
    public func send<system>(recipient : Principal, notification : Types.Notification) {
      // The app asked, so the hour and the funnel it asked in count the ask,
      // whether or not there is anything to send it through.
      let now = Time.now();
      let hour = Metrics.hourOf(now);
      switch (notification.funnel) {
        case (?name) state.pipeline.openFunnel(name);
        case null {}
      };
      countAsk(hour, notification.funnel, #queued);

      switch configured {
        case (#err(why)) {
          note(why);
          countAsk(hour, notification.funnel, #dropped)
        };
        case (#ok(config)) {
          if (sender(config) == null) {
            note(#sender);
            countAsk(hour, notification.funnel, #dropped);
            return
          };
          // Before the add, so a send the ceiling refuses still counts what
          // expired.
          countExpired(state.outbox.sweep(now));
          let keylessId = nextUnkeyedId;
          if (notification.key == null) nextUnkeyedId := Ids.keyless(keylessId +% 1);
          let added = state.outbox.add(
            recipient,
            notification,
            keylessId,
            now + II_DEFAULT_RETENTION,
            config.capacityBytes,
            now
          );
          switch added {
            case null countAsk(hour, notification.funnel, #dropped);
            case (?{ lost }) {
              for (entry in lost.values()) Flush.count(state.pipeline, entry, #dropped);
              arm<system>()
            }
          }
        }
      }
    };

    /// Sends through this canister, and trusts it on a pull, in place of the
    /// `notification_sender` variable; `null` goes back to the variable. For a
    /// test canister retargeting Internet Identity at runtime, and not
    /// remembered across an upgrade.
    public func setSender(sender : ?Principal) {
      senderOverride := sender
    };

    /// This notification no longer needs anyone's attention. One Internet
    /// Identity does not have yet is deleted. One it has stays readable, marked
    /// `dismissed`, until it expires, so a device woken for it leaves it alone
    /// instead of showing a stand-in.
    public func dismiss(recipient : Principal, key : Text) {
      state.outbox.dismiss(recipient, key)
    };

    public func metrics() : Types.Metrics = {
      hours = state.pipeline.snapshot();
      funnels = state.pipeline.funnels();
      backlog = state.outbox.backlog();
      misconfigured = state.misconfigured
    };

    /// Drops a funnel's row. What it counted goes with it, and notifications
    /// still carrying it are counted in their hour alone.
    public func forgetFunnel(name : Text) {
      state.pipeline.forgetFunnel(name)
    }
  };

  /// What expired with Internet Identity holding it and no channel ever
  /// showing it, which is the delivery pipeline's quietest loss.
  func countExpired(expired : [Outbox.Entry]) {
    for (entry in expired.values()) Flush.count(state.pipeline, entry, #dropped)
  };

  /// A step of a notification that has no entry yet: the ask itself.
  func countAsk(hour : Time.Time, funnel : ?Text, event : Metrics.Event) {
    state.pipeline.record(hour, event, 1);
    switch funnel {
      case (?name) state.pipeline.recordFunnel(name, event, 1);
      case null {}
    }
  };

  /// Called once a channel has a notification to render: by Internet Identity,
  /// or by the app's own service worker as the recipient.
  public shared query ({ caller }) func _internet_identity_notification_content(
    id : Nat64
  ) : async ?Types.Content {
    if (not isReaderOf(id, caller)) return null;
    state.outbox.contentOf(id, Time.now())
  };

  /// Delivered. Content stays until it expires, because another of the user's
  /// devices may still pull it.
  public shared ({ caller }) func _internet_identity_notification_received(id : Nat64) : async () {
    if (not isReaderOf(id, caller)) return;
    if (not state.outbox.holds(id)) return;
    if (not state.outbox.markReceived(id, Time.now())) return;
    switch (state.outbox.entryOf(id)) {
      case (?entry) Flush.count(state.pipeline, entry, #received);
      case null {}
    }
  };

  /// Somebody acted on the notification a channel showed them.
  public shared ({ caller }) func _internet_identity_notification_opened(id : Nat64) : async () {
    if (not isReaderOf(id, caller)) return;
    if (not state.outbox.markOpened(id, Time.now())) return;
    switch (state.outbox.entryOf(id)) {
      case (?entry) Flush.count(state.pipeline, entry, #opened);
      case null {}
    }
  };

  /// Internet Identity pulling this notification for its account, or that
  /// account calling as itself.
  ///
  /// Every holder of a notification-pull delegation for this app has caller
  /// info for their own account, so the account is what separates them: an id
  /// is derived from the recipient and a key, so whoever knows both can name
  /// another account's notification.
  func isReaderOf(id : Nat64, caller : Principal) : Bool {
    let ?entry = state.outbox.entryOf(id) else return false;
    let signedAccount = switch (senderInfo()) {
      case (?info) ?info.account;
      case null null
    };
    CallerInfo.mayRead(entry.recipient, caller, signedAccount)
  };

  /// Internet Identity signed this call's caller info, and it names our own
  /// application: the derivation origin where one is configured, since that is
  /// the origin a pull delegation is minted for. Anything else is not ours to
  /// answer.
  func senderInfo() : ?CallerInfo.SenderInfo {
    let #ok(config) = configured else return null;
    let ?signer = sender(config) else return null;
    let ?info = CallerInfo.read(signer) else return null;
    if (info.origin != Config.applicationOrigin(config)) return null;
    ?info
  };

  /// Who this canister sends through, and whose caller info it trusts: what
  /// `setSender` was given, or the configured variable.
  func sender(config : Config.Config) : ?Principal = switch senderOverride {
    case (?override_) ?override_;
    case null config.sender
  };

  func note(why : Types.Misconfigured) {
    switch state.misconfigured {
      case (?current) if (current.why == why) return;
      case null {}
    };
    state.misconfigured := ?{ why; since = Time.now() }
  };

  /// Sets the wake-up for when the outbox next has something to do: the
  /// coalesce window where anything is waiting, the due time where an entry is
  /// parked for later or accepted content expires, and no timer at all for an
  /// empty outbox. A call in
  /// flight carries its own wake-up, and one already set for later gives way to
  /// a nearer one.
  func arm<system>() = armAt<system>(state.outbox.nextDue());

  /// Sets the wake-up for when accepted content next expires, and for nothing
  /// waiting: what a flush does while the configuration is broken, since a
  /// wake-up for a waiting entry would come back at once to the same answer.
  /// That expiry is always ahead, because the flush has just swept everything
  /// up to now.
  func armForExpiry<system>() = armAt<system>(state.outbox.nextExpiry());

  func armAt<system>(next : ?Time.Time) {
    if (flushing) return;
    let ?due = next else return;

    let now = Time.now();
    let soonest = now + COALESCE;
    let at = if (due > soonest) due else soonest;
    switch armed {
      case (?(_, when)) if (when <= at) return;
      case null {}
    };
    switch armed {
      case (?(timer, _)) Timer.cancelTimer(timer);
      case null {}
    };
    armed := ?(
      Timer.setTimer<system>(
        #nanoseconds(Int.abs(at - now)),
        func() : async () { await flush() }
      ),
      at
    )
  };

  func flush() : async () {
    armed := null;
    if (flushing) return;

    // Expired content goes, and is counted, whatever the configuration. A
    // flush that stops at a misconfiguration wakes only for the next expiry.
    let now = Time.now();
    countExpired(state.outbox.sweep(now));

    let config = switch configured {
      case (#err(why)) { note(why); return armForExpiry<system>() };
      case (#ok(c)) c
    };
    let ?signer = sender(config) else {
      note(#sender);
      return armForExpiry<system>()
    };

    state.outbox.promote(now);
    let (batch, expired) = state.outbox.sendable(state.outbox.take(state.batchLimit), now);
    for (entry in expired.values()) {
      Flush.count(state.pipeline, entry, #dropped)
    };

    // Nothing is sendable yet: a parked entry still has its turn coming.
    if (batch.size() == 0) return arm<system>();

    flushing := true;
    let outcome = try {
      Flush.outcomeOf(
        await II.service(signer).app_send_notification(
          Flush.arg(config.origin, config.derivationOrigin, batch)
        )
      )
    } catch (_) {
      #unreachable
    };
    flushing := false;

    switch outcome {
      case (#tooMany(limit)) state.batchLimit := limit;
      case (#notAuthorized) note(#notAuthorizedSender);
      case (#frontendNotListed) note(#notListedFrontend);
      // Internet Identity took a notification, so nothing is misconfigured any
      // more.
      case (#answered(notAccepted)) if (Flush.hasAccepted(batch, notAccepted)) state.misconfigured := null;
      case (#unreachable) {}
    };

    Flush.apply(state.outbox, state.pipeline, batch, outcome, now);
    arm<system>()
  };

  // Runs on every install and every upgrade. A timer does not survive one, so
  // an outbox that did is picked up here rather than waiting for a send. A
  // fresh install has nothing queued, which arming answers with no timer.
  arm<system>()
}
