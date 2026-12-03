import Int "mo:core/Int";
import List "mo:core/List";
import Nat "mo:core/Nat";
import Nat64 "mo:core/Nat64";
import Principal "mo:core/Principal";
import Set "mo:core/Set";
import Text "mo:core/Text";
import Time "mo:core/Time";
import Timer "mo:core/Timer";
import Error "mo:core/Error";
import CallerInfo "Internal/CallerInfo";
import Config "Internal/Config";
import Flush "Internal/Flush";
import II "Internal/II";
import Ids "Internal/Ids";
import Input "Internal/Input";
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
///   include Notifications<system>(notificationState, null);
///
///   public shared ({ caller }) func sendMessage(to : Principal, text : Text) : async () {
///     notifications.send(to, {
///       title = "New message"; body = ?text; url = ?"/chats/7";
///       key = ?("chat-" # Principal.toText(caller));
///       urgency = null; expiresIn = null; delay = null; funnel = null; metadata = null;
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
/// binding here is transient. `onError` is called with each error as it is
/// seen, from the library's own timer and never inside `send`, so a trap in it
/// cannot roll back the app's call; it loses that one report and nothing else.
/// At most 100 reports wait for it, and past that new ones are counted and kept
/// in `metrics()` but not reported.
mixin<system>(state : State.State, onError : ?(Types.ErrorSeen -> ())) {

  // Transient, so an upgraded canister takes the values this version carries.
  // Stable ones would keep whatever the version that installed it stored.

  /// How long sends accumulate before one call carries them. Urgency decides
  /// which lane drains first, not call timing, so everything waits for it.
  transient let COALESCE : Nat = 2_000_000_000;

  /// How many errors wait for `onError`.
  transient let KEEP_REPORTS : Nat = 100;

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

  /// The recipients of the batch out with Internet Identity, less any the app
  /// resumed since it went out: a refusal in its answer pauses only these.
  /// Only one batch is out at a time, and an upgrade waits for its answer.
  transient let recipientsOut = Set.empty<Principal>();
  transient var senderOverride : ?Principal = null;

  /// Errors waiting for `onError`, oldest first, and whether a timer is set
  /// to hand them over.
  transient let reports = List.empty<Types.ErrorSeen>();
  transient var isReporting : Bool = false;

  transient let notifications = object {

    /// Sends a notification, or updates the one this recipient's `key` already
    /// names. Never traps, never awaits: a notification is an aside to
    /// whatever the app was actually doing. Input it cannot use as given is
    /// fixed, and the notification goes out; see `Types.Notification` for each
    /// field's limits. What was fixed, and what goes wrong afterwards, shows up
    /// in `metrics()`.
    public func send<system>(recipient : Principal, given : Types.Notification) {
      let now = Time.now();
      let origin = switch configured {
        case (#ok(config)) config.origin;
        case (#err(_)) ""
      };
      let { notification; lifetime; delay; issues } = Input.normalize(given, origin);
      let hour = Metrics.hourOf(now);

      // Internet Identity refused this recipient recently: the send is counted
      // as paused and nothing else, until the pause ends and a send tests them
      // again.
      if (state.outbox.isPaused(recipient, now)) {
        switch (notification.funnel) {
          case (?name) state.pipeline.openFunnel(name);
          case null {}
        };
        return countAsk(hour, notification.funnel, #paused)
      };

      for (issue in issues.values()) {
        recordError(
          issue.kind,
          {
            field = ?issue.field;
            value = issue.value;
            recipient = ?recipient;
            key = notification.key;
            detail = issue.detail
          }
        )
      };

      // The app asked, so the hour and the funnel it asked in count the ask,
      // whether or not there is anything to send it through.
      switch (notification.funnel) {
        case (?name) state.pipeline.openFunnel(name);
        case null {}
      };
      countAsk(hour, notification.funnel, #queued);
      func refused(kind : Types.ErrorKind, detail : Text) {
        countAsk(hour, notification.funnel, #dropped);
        recordError(kind, { field = null; value = null; recipient = ?recipient; key = notification.key; detail })
      };

      if (recipient.isAnonymous()) {
        refused(#anonymousRecipient, "the anonymous principal, nobody to send to");
        return reportErrors<system>()
      };

      switch configured {
        case (#err(why)) {
          note(why);
          countAsk(hour, notification.funnel, #dropped)
        };
        case (#ok(config)) {
          if (sender(config) == null) {
            note(#sender);
            countAsk(hour, notification.funnel, #dropped);
            return reportErrors<system>()
          };
          // Before the add, so a send the ceiling refuses still counts what
          // expired.
          countExpiredUnseen(state.outbox.sweep(now));
          let keylessId = nextUnkeyedId;
          if (notification.key == null) nextUnkeyedId := Ids.keyless(keylessId +% 1);
          // A resend of one not yet with Internet Identity is due no later
          // than it was, since a delay never postpones what is already
          // waiting, and no earlier than a time Internet Identity's answer
          // set.
          let pendingId = switch (notification.key) {
            case (?key) ?Ids.keyed(recipient, key);
            case null null
          };
          let (pendingDueAt, iiHoldUntil) = switch pendingId {
            case (?pending) (state.outbox.pendingDueAt(pending), state.outbox.iiHoldUntil(pending));
            case null (null, null)
          };
          // It goes out when its delay is up, or sooner where a resend keeps
          // an earlier time, and expires its lifetime after that. A hold from
          // Internet Identity moves when it goes, not when it expires.
          let goesOutAt = switch pendingDueAt {
            case (?pending) Int.max(Int.min(pending, now + delay), now);
            case null now + delay
          };
          let added = state.outbox.add(
            recipient,
            notification,
            keylessId,
            goesOutAt + lifetime,
            config.capacityBytes,
            now
          );
          switch added {
            case null refused(#overCapacity, "does not fit " # config.capacityBytes.toText() # " bytes, even after eviction");
            case (?{ id; lost }) {
              for (entry in lost.values()) {
                Flush.count(state.pipeline, entry, #dropped);
                recordError(#evicted, Metrics.forRecipient(entry.recipient, "evicted to make room"))
              };
              switch pendingDueAt {
                case (?pending) {
                  let floor = switch iiHoldUntil {
                    case (?hold) hold;
                    case null 0
                  };
                  state.outbox.reschedule(id, Int.max(Int.min(pending, now + delay), floor), now)
                };
                case null if (delay > 0) state.outbox.reschedule(id, now + delay, now)
              };
              arm<system>()
            }
          }
        }
      };
      reportErrors<system>()
    };

    /// Sends through this canister, and trusts it on a pull, in place of the
    /// `notification_sender` variable; `null` goes back to the variable. For a
    /// test canister retargeting Internet Identity at runtime, and not
    /// remembered across an upgrade.
    public func setSender(sender : ?Principal) {
      senderOverride := sender
    };

    /// Sends to `recipient` are queued again at once. A refusal from Internet
    /// Identity, no channel or no such recipient, pauses a recipient: sends to
    /// them are counted as `paused` and not queued, for ten minutes at first,
    /// doubling every four days they stay unreachable, up to a day. An
    /// accepted notification ends the pause, and so does this, for an app that
    /// knows the recipient is back, such as when they sign in. Does nothing
    /// for a recipient who is not paused.
    public func resume(recipient : Principal) {
      state.outbox.resume(recipient);
      recipientsOut.remove(Principal.compare, recipient)
    };

    /// This notification no longer needs anyone's attention. One Internet
    /// Identity does not have yet is deleted. One it has stays readable, marked
    /// `dismissed`, until it expires, so a device woken for it leaves it alone
    /// instead of showing a stand-in.
    public func dismiss(recipient : Principal, key : Text) {
      state.outbox.dismiss(recipient, key)
    };

    /// The delivery pipeline, hour by hour: counts, and the funnel names the
    /// app chose. Review those names before exposing it publicly.
    public func metrics() : Types.Metrics = {
      hours = state.pipeline.snapshot();
      funnels = state.pipeline.funnels();
      backlog = state.outbox.backlog();
      misconfigured = state.misconfigured
    };

    /// The last 50 errors, newest first, with the value that caused each.
    ///
    /// They hold user data: the values an app passed, such as the text of a
    /// chat message given as a title, and who they were for. The library
    /// exposes nothing by itself, so a method an app writes to expose them is
    /// for its operators alone.
    public func recentErrors() : [Types.ErrorSeen] = state.pipeline.recentErrors;

    /// Drops a funnel's row. What it counted goes with it, and notifications
    /// still carrying it are counted in their hour alone. `name` is cleaned as
    /// `send` cleans a notification's `funnel`, so the name the app sent finds
    /// its row.
    public func forgetFunnel(name : Text) {
      let ?cleaned = Input.funnel(name) else return;
      state.pipeline.forgetFunnel(cleaned)
    }
  };

  /// Counts an error and queues it for `onError`.
  func recordError(kind : Types.ErrorKind, occurrence : Metrics.Occurrence) {
    let seen = state.pipeline.recordError(Time.now(), kind, occurrence);
    switch onError {
      case (?_) if (reports.size() < KEEP_REPORTS) reports.add(seen);
      case null {}
    }
  };

  /// Hands the errors waiting for `onError` over from a timer of the
  /// library's own.
  func reportErrors<system>() {
    if (isReporting or reports.size() == 0) return;
    isReporting := true;
    ignore Timer.setTimer<system>(#nanoseconds(0), handOverReports)
  };

  /// Takes the waiting errors and calls `onError` with each in a message of
  /// its own, so a trap in it rolls back that call alone, losing that report,
  /// rather than leaving the others queued with nothing set to hand them over.
  func handOverReports() : async () {
    isReporting := false;
    let ?handler = onError else return;
    let taken = reports.toArray();
    reports.clear();
    for (report in taken.values()) {
      try { await async { handler(report) } } catch (_) {}
    }
  };

  /// What expired with Internet Identity holding it and no channel ever
  /// showing it, which is the delivery pipeline's quietest loss.
  func countExpiredUnseen(expired : [Outbox.Entry]) {
    for (entry in expired.values()) {
      Flush.count(state.pipeline, entry, #dropped);
      recordError(#expiredUnseen, Metrics.forRecipient(entry.recipient, "expired with no channel showing it"))
    }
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
    let ?content = state.outbox.contentOf(id, Time.now()) else return null;
    // A path is joined to the frontend as it is configured now, so what is
    // queued follows a switch between frontends of one derivation origin.
    switch (content.url, configured) {
      case (?path, #ok(config)) if (path.startsWith(#char '/')) return ?{
        content with url = ?Input.absolute(config.origin, path)
      };
      case _ {}
    };
    ?content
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

  /// Records what keeps notifications in the outbox: the current state, and
  /// one more error of its kind for this attempt.
  func note(why : Types.Misconfigured) {
    let (kind, detail) : (Types.ErrorKind, Text) = switch why {
      case (#origin) (#originUnset, "notification_origin is unset or empty");
      case (#sender) (#senderUnset, "notification_sender is unset or not a principal");
      case (#notAuthorizedSender) (#notAuthorizedSender, "the application does not list this canister as a sender");
      case (#notListedFrontend) (#notListedFrontend, "the derivation origin does not list notification_origin")
    };
    recordError(kind, Metrics.about(detail));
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
        func() : async () {
          await flush();
          reportErrors<system>()
        }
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
    countExpiredUnseen(state.outbox.sweep(now));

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
      Flush.count(state.pipeline, entry, #dropped);
      recordError(#expiredUnsent, Metrics.forRecipient(entry.recipient, "expired before it was sent"))
    };

    // Nothing is sendable yet: a parked entry still has its turn coming.
    if (batch.size() == 0) return arm<system>();

    recipientsOut.clear();
    for (entry in batch.values()) recipientsOut.add(Principal.compare, entry.recipient);
    flushing := true;
    let outcome = try {
      Flush.outcomeOf(
        await II.service(signer).app_send_notification(
          Flush.arg(config.origin, config.derivationOrigin, batch)
        )
      )
    } catch (error) {
      #callFailed("reject code " # debug_show (error.code()) # ": " # error.message())
    };
    flushing := false;
    // The answer is counted at the time it came back.
    let answeredAt = Time.now();

    switch outcome {
      case (#tooMany(limit)) state.batchLimit := limit;
      case (#notAuthorized) note(#notAuthorizedSender);
      case (#frontendNotListed) note(#notListedFrontend);
      // Internet Identity took a notification, so nothing is misconfigured any
      // more.
      case (#answered(notAccepted)) if (Flush.hasAccepted(batch, notAccepted)) state.misconfigured := null;
      case (#callFailed(_) or #internalError(_)) {}
    };

    Flush.apply(
      state.outbox,
      state.pipeline,
      batch,
      outcome,
      answeredAt,
      recordError,
      func(recipient) = recipientsOut.contains(Principal.compare, recipient)
    );
    recipientsOut.clear();
    arm<system>()
  };

  // Runs on every install and every upgrade. A timer does not survive one, so
  // an outbox that did is picked up here rather than waiting for a send. A
  // fresh install has nothing queued, which arming answers with no timer.
  arm<system>()
}
