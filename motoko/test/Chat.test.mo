import Array "mo:core/Array";
import List "mo:core/List";
import Map "mo:core/Map";
import Int "mo:core/Int";
import Nat "mo:core/Nat";
import Principal "mo:core/Principal";
import Text "mo:core/Text";
import Time "mo:core/Time";
import Flush "../src/Internal/Flush";
import Ids "../src/Internal/Ids";
import II "../src/Internal/II";
import Metrics "../src/Internal/Metrics";
import Outbox "../src/Internal/Outbox";
import Pauses "../src/Internal/Pauses";
import Types "../src/Types";

// A chat app and an Internet Identity, both fake, so scenarios can be run
// without a replica. The library's async shell is a batch, a call and
// `Flush.apply`; everything worth checking is on this side of the await.

let HOUR = 3_600_000_000_000;
let MINUTE = 60_000_000_000;
/// Internet Identity's default, as the library mirrors it.
let RETENTION = 5 * MINUTE;
let CAPACITY = 1_073_741_824;

type World = {
  outbox : Outbox.State;
  pipeline : Metrics.State;
  /// Who Internet Identity knows, and whether they have a channel.
  known : Map.Map<Principal, Bool>;
  /// How many notifications the origin may have in flight before II defers.
  var roomPerFlush : Nat;
  var batchLimit : Nat
};

func world(roomPerFlush : Nat) : World = {
  outbox = Outbox.empty();
  pipeline = Metrics.empty();
  known = Map.empty<Principal, Bool>();
  var roomPerFlush = roomPerFlush;
  var batchLimit = 1_000
};

func user(n : Nat) : Principal = Principal.fromBlob(Text.encodeUtf8("user-" # n.toText()));

func reachable(w : World, p : Principal) = w.known.add(Principal.compare, p, true);
func noChannel(w : World, p : Principal) = w.known.add(Principal.compare, p, false);

func message(key : Text, urgency : ?Types.Urgency, expiresIn : ?Time.Duration) : Types.Notification = {
  title = "New message";
  body = ?"hello";
  url = null;
  key = ?key;
  urgency;
  expiresIn;
  delay = null;
  funnel = null;
  metadata = null
};

/// Sends as the library does: a paused recipient is counted and not queued,
/// and a resend is due no later than it was and no earlier than a time
/// Internet Identity's answer set.
func send(w : World, to : Principal, note : Types.Notification, now : Int) {
  let lifetime = switch (note.expiresIn) {
    case (?duration) Time.toNanoseconds(duration);
    case null RETENTION
  };
  let delay = switch (note.delay) {
    case (?duration) Time.toNanoseconds(duration);
    case null 0
  };
  if (w.outbox.isPaused(to, now)) return w.pipeline.record(now, #paused, 1);
  w.pipeline.record(now, #queued, 1);
  let pending = switch (note.key) {
    case (?key) ?Ids.keyed(to, key);
    case null null
  };
  let (pendingDueAt, iiHoldUntil) = switch pending {
    case (?id) (w.outbox.pendingDueAt(id), w.outbox.iiHoldUntil(id));
    case null (null, null)
  };
  let goesOutAt = switch pendingDueAt {
    case (?due) Int.max(Int.min(due, now + delay), now);
    case null now + delay
  };
  switch (w.outbox.add(to, note, 0, goesOutAt + lifetime, CAPACITY, now)) {
    case (?{ id }) switch pendingDueAt {
      case (?due) {
        let floor = switch iiHoldUntil { case (?hold) hold; case null 0 };
        w.outbox.reschedule(id, Int.max(Int.min(due, now + delay), floor), now)
      };
      case null if (delay > 0) w.outbox.reschedule(id, now + delay, now)
    };
    case null {}
  }
};

/// Every recipient of a batch is still one a refusal pauses: nobody resumed.
func everyoneOut(_ : Principal) : Bool = true;

/// What `Flush.apply` reports, which these scenarios do not look at.
func noErrors(_ : Types.ErrorKind, _ : Metrics.Occurrence) {};

/// One flush: what Internet Identity would answer, applied the way the mixin
/// applies it.
func flush(w : World, now : Int) : { sent : Nat; accepted : Nat } {
  ignore w.outbox.sweep(now);
  w.outbox.promote(now);
  let (batch, _) = w.outbox.sendable(w.outbox.take(w.batchLimit), now);
  if (batch.size() == 0) return { sent = 0; accepted = 0 };

  let refused = batch.filterMap<Outbox.Entry, II.NotAccepted>(
    func(entry) {
      switch (w.known.get(Principal.compare, entry.recipient)) {
        case null ?{
          id = entry.id;
          recipient = entry.recipient;
          reason = #NoSuchRecipient
        };
        case (?false) ?{
          id = entry.id;
          recipient = entry.recipient;
          reason = #NoChannel
        };
        case (?true) null
      }
    }
  );

  // Capacity: anything beyond the origin's room this flush is deferred.
  let taken : Nat = batch.size() - refused.size();
  let deferred : Nat = if (taken > w.roomPerFlush) taken - w.roomPerFlush else 0;
  let deferrals = Array.tabulate<II.NotAccepted>(
    deferred,
    func(i) {
      let entry = batch[batch.size() - 1 - i];
      {
        id = entry.id;
        recipient = entry.recipient;
        reason = #Deferred {
          retry_after = Int.abs(now + MINUTE).toNat64()
        }
      }
    }
  );

  let notAccepted = refused.concat(deferrals);
  Flush.apply(w.outbox, w.pipeline, batch, #answered(notAccepted), now, noErrors, everyoneOut);
  { sent = batch.size(); accepted = batch.size() - notAccepted.size() }
};

func totals(w : World) : {
  queued : Nat;
  accepted : Nat;
  dropped : Nat;
  deferred : Nat;
  paused : Nat
} {
  var queued = 0;
  var accepted = 0;
  var dropped = 0;
  var deferred = 0;
  var paused = 0;
  for (bucket in w.pipeline.snapshot().values()) {
    queued += bucket.counts.queued;
    accepted += bucket.counts.accepted;
    dropped += bucket.counts.dropped;
    deferred += bucket.counts.deferred;
    paused += bucket.counts.paused
  };
  { queued; accepted; dropped; deferred; paused }
};

// A small group of active people: every message reaches everyone, in one call.
do {
  let w = world(1_000);
  for (i in Nat.range(0, 5)) reachable(w, user(i));

  for (i in Nat.range(1, 5)) {
    send(w, user(i), message("chat-room", null, null), HOUR)
  };

  let result = flush(w, HOUR);
  assert result.sent == 4;
  assert result.accepted == 4;
  assert w.outbox.backlog() == 0
};

// A large group of mostly dormant people: the first message costs a refusal
// each, which pauses them, and a later message within the pause is not queued
// for them and counted as paused.
do {
  let w = world(10_000);
  for (i in Nat.range(0, 1_000)) {
    if (i < 50) reachable(w, user(i)) else {}
  };

  for (i in Nat.range(0, 1_000)) {
    send(w, user(i), message("chat-big", null, null), HOUR)
  };
  let first = flush(w, HOUR);
  assert first.sent == 1_000;
  assert first.accepted == 50;

  assert w.outbox.backlog() == 0;
  assert totals(w).dropped == 950;

  // Second message, same conversation, within the pause.
  for (i in Nat.range(0, 1_000)) {
    send(w, user(i), message("chat-big", null, null), HOUR + MINUTE)
  };
  let second = flush(w, HOUR + MINUTE);
  assert second.sent == 50;
  assert second.accepted == 50;
  assert totals(w).paused == 950;
  assert totals(w).queued == 1_050
};

// A campaign must not starve the chat, and the chat must not starve the
// campaign: lanes give the urgent traffic most of a batch and the campaign
// the rest, every batch.
do {
  let w = world(10_000);
  for (i in Nat.range(0, 200)) reachable(w, user(i));

  for (i in Nat.range(0, 100)) {
    send(w, user(i), message("campaign-" # i.toText(), ?#veryLow, null), HOUR)
  };
  for (i in Nat.range(100, 200)) {
    send(w, user(i), message("chat-" # i.toText(), ?#high, null), HOUR)
  };

  w.outbox.promote(HOUR);
  let batch = w.outbox.take(15);

  var urgent = 0;
  var campaign = 0;
  for (entry in batch.values()) {
    if (entry.lane == 0) urgent += 1 else campaign += 1
  };

  // Weights are 8 : 4 : 2 : 1, so a fifteen-entry batch is mostly urgent —
  // and the campaign still moves.
  assert urgent == 14 and campaign == 1
};

// Deferral is not refusal: the entry comes back when Internet Identity asked
// for it, and what fits is accepted then.
do {
  let w = world(2);
  for (i in Nat.range(0, 5)) reachable(w, user(i));
  for (i in Nat.range(0, 5)) {
    send(w, user(i), message("m-" # i.toText(), null, null), HOUR)
  };

  let first = flush(w, HOUR);
  assert first.accepted == 2;
  assert w.outbox.backlog() == 3;

  // Not yet due, so nothing moves.
  assert flush(w, HOUR + 60).sent == 0;

  w.roomPerFlush := 10;
  let second = flush(w, HOUR + MINUTE);
  assert second.sent == 3 and second.accepted == 3;
  assert w.outbox.backlog() == 0
};

// A refused notification is dropped, once, and its content goes with it.
do {
  let w = world(10);
  noChannel(w, user(0));
  send(w, user(0), message("m", null, ?#nanoseconds(HOUR)), HOUR);

  assert flush(w, HOUR).accepted == 0;
  assert w.outbox.backlog() == 0;
  switch (w.outbox.contentOf(Ids.keyed(user(0), "m"), 0)) {
    case null {};
    case (?_) assert false
  };
  assert totals(w).dropped == 1
};

// A send to a paused recipient counts paused and nothing else.
do {
  let w = world(10);
  noChannel(w, user(0));
  send(w, user(0), message("m", null, null), HOUR);
  ignore flush(w, HOUR);
  let before = totals(w);

  send(w, user(0), message("m", null, null), HOUR + 1);

  let after = totals(w);
  assert w.outbox.backlog() == 0;
  assert after.paused == 1;
  assert after.queued == before.queued and after.accepted == before.accepted;
  assert after.dropped == before.dropped and after.deferred == before.deferred
};

// A send after the pause tests the recipient, and a refusal grows the pause
// from the first refusal.
do {
  let w = world(10);
  noChannel(w, user(0));
  send(w, user(0), message("m", null, null), HOUR);
  ignore flush(w, HOUR);
  assert w.outbox.isPaused(user(0), HOUR + Pauses.FIRST_PAUSE - 1);

  let later = HOUR + Pauses.PAUSE_DOUBLING;
  send(w, user(0), message("m", null, null), later);
  let tested = flush(w, later);
  assert tested.sent == 1 and tested.accepted == 0;
  assert w.outbox.isPaused(user(0), later + 2 * Pauses.FIRST_PAUSE - 1);
  assert not w.outbox.isPaused(user(0), later + 2 * Pauses.FIRST_PAUSE)
};

// An accepted notification ends the pause, and so does `resume`.
do {
  let w = world(10);
  noChannel(w, user(0));
  noChannel(w, user(1));
  send(w, user(0), message("m", null, null), HOUR);
  send(w, user(1), message("m", null, null), HOUR);
  ignore flush(w, HOUR);

  reachable(w, user(0));
  let later = HOUR + Pauses.FIRST_PAUSE;
  send(w, user(0), message("m", null, null), later);
  assert flush(w, later).accepted == 1;
  assert not w.outbox.isPaused(user(0), later + 1);
  assert w.outbox.pauses.get(user(0)) == null;

  w.outbox.resume(user(1));
  w.outbox.resume(user(1));
  reachable(w, user(1));
  send(w, user(1), message("m", null, null), HOUR + 1);
  assert flush(w, HOUR + 1).accepted == 1
};

// A resend does not move a notification before the retry time Internet
// Identity asked for.
do {
  let w = world(0);
  reachable(w, user(0));
  send(w, user(0), message("m", null, null), HOUR);
  assert flush(w, HOUR).accepted == 0;

  send(w, user(0), message("m", null, null), HOUR + 1);

  assert w.outbox.nextDue() == ?(HOUR + MINUTE);
  assert flush(w, HOUR + 1).sent == 0;
  w.roomPerFlush := 10;
  assert flush(w, HOUR + MINUTE).accepted == 1
};

// Nor before the wait after the configuration was refused.
do {
  let w = world(10);
  reachable(w, user(0));
  send(w, user(0), message("m", null, null), HOUR);
  w.outbox.promote(HOUR);
  Flush.apply(w.outbox, w.pipeline, w.outbox.take(10), #notAuthorized, HOUR, noErrors, everyoneOut);

  send(w, user(0), message("m", null, null), HOUR + 1);

  assert w.outbox.nextDue() == ?(HOUR + Flush.MISCONFIGURED_RETRY);
  assert flush(w, HOUR + 1).sent == 0
};

func answered(batch : [Outbox.Entry], reason : II.NotAcceptedReason) : Flush.Outcome = #answered(
  batch.map<Outbox.Entry, II.NotAccepted>(func(entry) = { id = entry.id; recipient = entry.recipient; reason })
);

func lasting(minutes : Nat) : Types.Notification = message("m", null, ?#minutes(minutes));

// A resend while its batch is out waits for the retry Internet Identity asked
// for the batch, with its own content.
do {
  let w = world(10);
  reachable(w, user(0));
  send(w, user(0), message("m", null, null), HOUR);
  w.outbox.promote(HOUR);
  let batch = w.outbox.take(10);

  send(w, user(0), { message("m", null, null) with body = ?"newer" }, HOUR + 1);
  let retryAfter = HOUR + MINUTE;
  Flush.apply(w.outbox, w.pipeline, batch, answered(batch, #Deferred { retry_after = Int.abs(retryAfter).toNat64() }), HOUR + 2, noErrors, everyoneOut);

  assert w.outbox.backlog() == 1;
  assert w.outbox.nextDue() == ?retryAfter;
  assert flush(w, HOUR + 3).sent == 0;
  switch (w.outbox.contentOf(Ids.keyed(user(0), "m"), HOUR + 3)) {
    case (?content) assert content.body == ?"newer";
    case null assert false
  };
  assert flush(w, retryAfter).accepted == 1
};

// And waits out the configuration refused for the batch.
do {
  let w = world(10);
  reachable(w, user(0));
  send(w, user(0), message("m", null, null), HOUR);
  w.outbox.promote(HOUR);
  let batch = w.outbox.take(10);

  send(w, user(0), message("m", null, null), HOUR + 1);
  Flush.apply(w.outbox, w.pipeline, batch, #notAuthorized, HOUR + 2, noErrors, everyoneOut);

  assert w.outbox.nextDue() == ?(HOUR + 2 + Flush.MISCONFIGURED_RETRY);
  assert flush(w, HOUR + 3).sent == 0
};

// A refusal of a batch a resend replaced still pauses the recipient, and the
// replacement stands.
do {
  let w = world(10);
  noChannel(w, user(0));
  send(w, user(0), message("m", null, null), HOUR);
  w.outbox.promote(HOUR);
  let batch = w.outbox.take(10);

  send(w, user(0), message("m", null, null), HOUR + 1);
  Flush.apply(w.outbox, w.pipeline, batch, answered(batch, #NoChannel), HOUR + 2, noErrors, everyoneOut);

  assert w.outbox.isPaused(user(0), HOUR + 2);
  assert w.outbox.backlog() == 1;
  assert totals(w).dropped == 0
};

// A short-lived resend does not lose the retry time Internet Identity asked
// for, for a longer-lived one after it.
do {
  let w = world(10);
  reachable(w, user(0));
  send(w, user(0), lasting(60), HOUR);
  w.outbox.promote(HOUR);
  let batch = w.outbox.take(10);
  let retryAfter = HOUR + 20 * MINUTE;
  Flush.apply(w.outbox, w.pipeline, batch, answered(batch, #Deferred { retry_after = Int.abs(retryAfter).toNat64() }), HOUR, noErrors, everyoneOut);

  send(w, user(0), lasting(10), HOUR + 1);
  send(w, user(0), lasting(60), HOUR + 2);

  assert w.outbox.nextDue() == ?retryAfter;
  assert flush(w, retryAfter - 1).sent == 0;
  assert flush(w, retryAfter).accepted == 1
};

// The expiry counts from when a held notification goes out: held 30 minutes
// with 5 to live, then sent again at minute 1 held 30 with 60 to live, it
// goes at minute 30 and not before.
do {
  let w = world(10);
  reachable(w, user(0));
  func heldWith(delayMinutes : Nat, expiryMinutes : Nat) : Types.Notification = {
    message("m", null, ?#minutes(expiryMinutes)) with delay = ?#minutes(delayMinutes)
  };

  send(w, user(0), heldWith(30, 5), HOUR);
  send(w, user(0), heldWith(30, 60), HOUR + MINUTE);

  assert w.outbox.nextDue() == ?(HOUR + 30 * MINUTE);
  assert flush(w, HOUR + 30 * MINUTE - 1).sent == 0;
  switch (w.outbox.entryOf(Ids.keyed(user(0), "m"))) {
    case (?entry) assert entry.expiresAt == HOUR + 90 * MINUTE;
    case null assert false
  };
  let flushed = flush(w, HOUR + 30 * MINUTE);
  assert flushed.sent == 1 and flushed.accepted == 1
};

// A resend that goes sooner expires its own lifetime from then: held 30
// minutes, then sent again at minute 1 held 5 with 10 to live, it goes at
// minute 6 and expires at minute 16.
do {
  let w = world(10);
  reachable(w, user(0));
  func heldWith(delayMinutes : Nat, expiryMinutes : Nat) : Types.Notification = {
    message("m", null, ?#minutes(expiryMinutes)) with delay = ?#minutes(delayMinutes)
  };

  send(w, user(0), heldWith(30, 60), HOUR);
  send(w, user(0), heldWith(5, 10), HOUR + MINUTE);

  assert w.outbox.nextDue() == ?(HOUR + 6 * MINUTE);
  switch (w.outbox.entryOf(Ids.keyed(user(0), "m"))) {
    case (?entry) assert entry.expiresAt == HOUR + 16 * MINUTE;
    case null assert false
  };
  assert flush(w, HOUR + 6 * MINUTE).accepted == 1
};

// Refused once, sent again once the pause is over, and refused again with the
// recipient resumed, or not, while the batch was out.
func refusedAgainAfter(isResumed : Bool) : (World, Bool) {
  let w = world(10);
  noChannel(w, user(0));
  send(w, user(0), message("m", null, null), HOUR);
  ignore flush(w, HOUR);

  let later = HOUR + Pauses.FIRST_PAUSE;
  send(w, user(0), message("m", null, null), later);
  w.outbox.promote(later);
  let batch = w.outbox.take(10);
  if (isResumed) w.outbox.resume(user(0));
  Flush.apply(w.outbox, w.pipeline, batch, answered(batch, #NoChannel), later + 1, noErrors, func(_) = not isResumed);
  (w, w.outbox.isPaused(user(0), later + 2))
};

// A resume while the batch is out outlasts its refusal: the next send is
// queued.
do {
  let (w, isPaused) = refusedAgainAfter(true);
  assert not isPaused;
  send(w, user(0), message("m", null, null), HOUR + 20 * MINUTE);
  assert w.outbox.backlog() == 1;
  assert totals(w).dropped == 2
};

// Without a resume, the refusal pauses the recipient again.
do {
  let (w, isPaused) = refusedAgainAfter(false);
  assert isPaused;
  send(w, user(0), message("m", null, null), HOUR + 20 * MINUTE);
  assert w.outbox.backlog() == 0
};

// A resend expiring before the retry time Internet Identity asked for expires
// unsent at its expiry, and its content goes then.
do {
  let w = world(10);
  reachable(w, user(0));
  send(w, user(0), message("m", null, ?#minutes(60)), HOUR);
  w.outbox.promote(HOUR);
  let batch = w.outbox.take(10);
  let retryAfter = HOUR + 30 * MINUTE;
  Flush.apply(w.outbox, w.pipeline, batch, answered(batch, #Deferred { retry_after = Int.abs(retryAfter).toNat64() }), HOUR, noErrors, everyoneOut);

  send(w, user(0), message("m", null, ?#minutes(5)), HOUR + 1);
  let expiry = HOUR + 1 + 5 * MINUTE;

  assert w.outbox.nextDue() == ?expiry;
  assert flush(w, expiry).sent == 0;
  switch (w.outbox.contentOf(Ids.keyed(user(0), "m"), expiry)) {
    case null {};
    case (?_) assert false
  };
  assert w.outbox.backlog() == 0
};

// A resend still shortens the retry after a failed call.
do {
  let w = world(10);
  reachable(w, user(0));
  send(w, user(0), message("m", null, null), HOUR);
  w.outbox.promote(HOUR);
  Flush.apply(w.outbox, w.pipeline, w.outbox.take(10), #callFailed("unreachable"), HOUR, noErrors, everyoneOut);

  send(w, user(0), message("m", null, null), HOUR + 1);

  assert flush(w, HOUR + 1).accepted == 1
};

// Everything accepted is kept until it expires, because a pull has to find
// content — and no longer, because nothing will pull it after that.
do {
  let w = world(10);
  reachable(w, user(0));
  send(w, user(0), message("kept", null, null), HOUR);
  ignore flush(w, HOUR);

  switch (w.outbox.contentOf(Ids.keyed(user(0), "kept"), 0)) {
    case (?content) assert content.title == "New message";
    case null assert false
  };

  ignore flush(w, HOUR + RETENTION);
  switch (w.outbox.contentOf(Ids.keyed(user(0), "kept"), 0)) {
    case null {};
    case (?_) assert false
  }
};

// A campaign nobody opens does not accumulate: each round's content goes when
// that round expires, so the canister holds one round rather than every one.
do {
  let w = world(10_000);
  for (i in Nat.range(0, 500)) reachable(w, user(i));

  for (round in Nat.range(0, 4)) {
    let at = HOUR + round * 2 * RETENTION;
    for (i in Nat.range(0, 500)) {
      send(
        w,
        user(i),
        message("campaign-" # round.toText() # "-" # i.toText(), ?#veryLow, null),
        at
      )
    };
    assert flush(w, at).accepted == 500
  };

  switch (w.outbox.contentOf(Ids.keyed(user(0), "campaign-0-0"), 0)) {
    case null {};
    case (?_) assert false
  };
  switch (w.outbox.contentOf(Ids.keyed(user(0), "campaign-3-0"), 0)) {
    case (?_) {};
    case null assert false
  }
};

// At the ceiling the campaign's entries go and the urgent one still gets in,
// and anything already accepted keeps its content.
do {
  let w = world(1);
  reachable(w, user(0));

  // One accepted notification, whose content must survive whatever follows.
  send(w, user(0), message("kept", null, null), HOUR);
  ignore flush(w, HOUR);

  // Now fill a tiny budget with campaign entries, then send something urgent.
  let tiny = 900;
  var i = 0;
  while (i < 20) {
    ignore w.outbox.add(
      user(0),
      message("camp-" # i.toText(), ?#veryLow, null),
      0,
      HOUR + RETENTION,
      tiny,
      HOUR
    );
    i += 1
  };
  let urgent = w.outbox.add(
    user(0),
    message("urgent", ?#high, null),
    0,
    HOUR + RETENTION,
    tiny,
    HOUR
  );

  var shed = 0;
  for (i in Nat.range(0, 20)) {
    if (not w.outbox.holds(Ids.keyed(user(0), "camp-" # i.toText()))) shed += 1
  };
  assert shed > 0;

  switch urgent {
    case (?{ id }) switch (w.outbox.contentOf(id, 0)) {
      case (?_) {};
      case null assert false
    };
    case null assert false
  };
  switch (w.outbox.contentOf(Ids.keyed(user(0), "kept"), 0)) {
    case (?_) {};
    case null assert false
  }
};

// A batch Internet Identity says is too large is not lost: nothing was
// enqueued, so the entries go back and the limit is remembered.
do {
  let w = world(10_000);
  for (i in Nat.range(0, 10)) reachable(w, user(i));
  for (i in Nat.range(0, 10)) {
    send(w, user(i), message("m-" # i.toText(), null, null), HOUR)
  };

  w.outbox.promote(HOUR);
  let batch = w.outbox.take(10);
  Flush.apply(w.outbox, w.pipeline, batch, #tooMany(4), HOUR, noErrors, everyoneOut);

  assert w.outbox.backlog() == 10;

  w.batchLimit := 4;
  let first = flush(w, HOUR);
  assert first.sent == 4 and first.accepted == 4;
  assert w.outbox.backlog() == 6
};

// A batch refused because the application does not list the frontend is not
// lost: nothing was enqueued, so the entries wait for the configuration to be
// fixed.
do {
  let w = world(10);
  for (i in Nat.range(0, 3)) reachable(w, user(i));
  for (i in Nat.range(0, 3)) {
    send(w, user(i), message("m-" # i.toText(), null, null), HOUR)
  };

  w.outbox.promote(HOUR);
  let batch = w.outbox.take(10);
  let outcome = Flush.outcomeOf(#Err(#NoSuchFrontend));
  switch outcome {
    case (#frontendNotListed) {};
    case _ assert false
  };
  Flush.apply(w.outbox, w.pipeline, batch, outcome, HOUR, noErrors, everyoneOut);

  assert w.outbox.backlog() == 3;
  assert totals(w).dropped == 0;
  // Not again at the next coalesce window.
  assert flush(w, HOUR + 2_000_000_000).sent == 0;
  let flushed = flush(w, HOUR + Flush.MISCONFIGURED_RETRY);
  assert flushed.sent == 3 and flushed.accepted == 3
};

// A batch refused for an unlisted sender waits without spending its retry: a
// second refusal drops nothing.
do {
  let w = world(10);
  reachable(w, user(0));
  send(w, user(0), message("m", null, null), HOUR);

  w.outbox.promote(HOUR);
  Flush.apply(w.outbox, w.pipeline, w.outbox.take(10), #notAuthorized, HOUR, noErrors, everyoneOut);
  assert w.outbox.backlog() == 1;
  assert flush(w, HOUR + 2_000_000_000).sent == 0;

  let later = HOUR + Flush.MISCONFIGURED_RETRY;
  w.outbox.promote(later);
  Flush.apply(w.outbox, w.pipeline, w.outbox.take(10), #notAuthorized, later, noErrors, everyoneOut);
  assert w.outbox.backlog() == 1;
  assert totals(w).dropped == 0
};

// An unlisted sender and an unlisted frontend are told apart.
do {
  switch (Flush.outcomeOf(#Err(#NoSuchSender))) {
    case (#notAuthorized) {};
    case _ assert false
  };
  switch (Flush.outcomeOf(#Err(#NoSuchFrontend))) {
    case (#frontendNotListed) {};
    case _ assert false
  }
};

// Only an accepted notification confirms the configuration: Internet Identity
// defers every entry while it is still fetching the sender list.
do {
  let w = world(10);
  send(w, user(0), message("a", null, null), HOUR);
  send(w, user(1), message("b", null, null), HOUR);
  let batch = w.outbox.take(10);
  func deferred(entry : Outbox.Entry) : II.NotAccepted = {
    id = entry.id;
    recipient = entry.recipient;
    reason = #Deferred { retry_after = Int.abs(HOUR + MINUTE).toNat64() }
  };

  assert not Flush.hasAccepted(batch, batch.map(deferred));
  assert Flush.hasAccepted(batch, [deferred(batch[1])])
};

// A send names the derivation origin only where one is configured.
do {
  let w = world(10);
  send(w, user(0), message("m", null, null), HOUR);
  w.outbox.promote(HOUR);
  let batch = w.outbox.take(10);

  let own = Flush.arg("https://app.example.com", null, batch);
  assert own.origin == "https://app.example.com";
  assert own.derivation_origin == null;

  let suite = Flush.arg("https://mail.suite.example", ?"https://suite.example", batch);
  assert suite.origin == "https://mail.suite.example";
  assert suite.derivation_origin == ?"https://suite.example";
  assert suite.notifications.size() == 1
};

// A call that never lands leaves the notification for its second attempt
// rather than dropping it.
do {
  let w = world(10);
  reachable(w, user(0));
  send(w, user(0), message("m", null, ?#nanoseconds(2 * HOUR)), HOUR);

  w.outbox.promote(HOUR);
  let batch = w.outbox.take(10);
  Flush.apply(w.outbox, w.pipeline, batch, #callFailed("unreachable"), HOUR, noErrors, everyoneOut);

  assert w.outbox.backlog() == 1;
  assert flush(w, HOUR + 60).sent == 0;
  assert flush(w, 3 * HOUR - 1).accepted == 1
};

// A batch the configuration refused, whose one-minute retry would land at or
// past its expiry, is dropped and reported as expired unsent.
do {
  let w = world(10);
  send(w, user(0), message("m", null, ?#seconds 30), HOUR);
  w.outbox.promote(HOUR);
  let reported = List.empty<Types.ErrorKind>();

  Flush.apply(w.outbox, w.pipeline, w.outbox.take(10), #notAuthorized, HOUR, func(kind, _) = reported.add(kind), everyoneOut);

  assert reported.toArray() == [#expiredUnsent];
  assert w.outbox.backlog() == 0;
  assert totals(w).dropped == 1
}
