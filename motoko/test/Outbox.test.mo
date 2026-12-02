import Array "mo:core/Array";
import Int "mo:core/Int";
import Ids "../src/Internal/Ids";
import List "mo:core/List";
import Map "mo:core/Map";
import Nat64 "mo:core/Nat64";
import Outbox "../src/Internal/Outbox";
import Principal "mo:core/Principal";
import Set "mo:core/Set";
import Types "../src/Types";

let alice = Principal.fromText("un4fu-tqaaa-aaaab-qadjq-cai");
let bob = Principal.fromText("ryjl3-tyaaa-aaaaa-aaaba-cai");

func id(added : ?Nat64) : Nat64 = switch added {
  case (?id) id;
  case null (0 : Nat64)
};
let HOUR = 3_600_000_000_000;

/// The id the outbox gave what it took, for a test that does not look at what
/// made room.
func addId(o : Outbox.State, recipient : Principal, notification : Types.Notification, keylessId : Nat64, defaultExpiry : Int, capacityBytes : Nat, now : Int) : ?Nat64 = switch (o.add(recipient, notification, keylessId, defaultExpiry, capacityBytes, now)) {
  case (?added) ?added.id;
  case null null
};

func note(title : Text, key : ?Text, urgency : ?{ #veryLow; #low; #normal; #high }) : Types.Notification = {
  title;
  body = ?"b";
  url = null;
  key;
  urgency;
  expiresIn = null;
  delay = null;
  funnel = null;
  metadata = null
};

// The same key is the same notification: the second send replaces the first.
do {
  let o = Outbox.empty();
  let first = addId(o, alice, note("one", ?"k", null), 0, HOUR, 1_000_000, 0);
  let second = addId(o, alice, note("two", ?"k", null), 0, HOUR, 1_000_000, 0);

  assert first == second;
  switch (o.contentOf(switch first { case (?id) id; case null (0 : Nat64) }, 0)) {
    case (?content) assert content.title == "two";
    case null assert false
  }
};

/// One of each ICRC-3 value, nested.
let everyKindOfValue : [(Text, Types.Value)] = [
  ("from", #Text "alice"),
  ("avatar", #Blob "\00\01\FF"),
  ("unread", #Nat 12),
  ("offset", #Int(-3)),
  ("thread", #Array([#Map([("id", #Text "7")])]))
];

// Metadata is kept with the content, for the recipient's service worker.
do {
  let o = Outbox.empty();
  let added = addId(o, alice, { note("x", ?"k", null) with metadata = ?everyKindOfValue }, 0, HOUR, 1_000_000, 0);

  switch (o.contentOf(id(added), 0)) {
    case (?content) assert content.metadata == ?everyKindOfValue;
    case null assert false
  }
};

// Metadata costs every name and value it holds: from + alice, avatar + three
// bytes, unread + one byte, offset + one byte, thread + id + 7, and eight bytes
// for each of the six map entries and seven values.
do {
  let o = Outbox.empty();
  ignore addId(o, alice, { note("x", ?"k", null) with metadata = ?everyKindOfValue }, 0, HOUR, 1_000_000, 0);

  assert o.bytes == 1 + 1 + 64 + 9 + 9 + 7 + 7 + 9 + 8 * (6 + 7)
};

// Metadata of many empty values counts for what storing them takes.
do {
  let o = Outbox.empty();
  let room = 1_000;
  func wide(key : Text, value : Types.Value) : Types.Notification = {
    note("x", ?key, null) with metadata = ?[("m", value)]
  };

  assert addId(o, alice, wide("array", #Array(Array.tabulate<Types.Value>(200, func(_) = #Text ""))), 0, HOUR, room, 0) == null;
  assert addId(o, alice, wide("map", #Map(Array.tabulate<(Text, Types.Value)>(100, func(_) = ("", #Blob "")))), 0, HOUR, room, 0) == null;
  assert addId(o, alice, note("x", ?"x", null), 0, HOUR, room, 0) != null
};

// Metadata counts toward the ceiling like the title and body do.
do {
  let o = Outbox.empty();
  // Room for the notification on its own, and not for its metadata too.
  let tiny = 100;
  // A hundred and four bytes, most of them nested two levels down.
  let heavy = {
    note("x", ?"x", null) with metadata = ?[("m", #Array([#Map([("n", #Text "mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm")])]))]
  };

  assert addId(o, alice, heavy, 0, HOUR, tiny, 0) == null;
  assert addId(o, alice, note("x", ?"x", null), 0, HOUR, tiny, 0) != null
};

// Text that is not ASCII counts its UTF-8 bytes toward the ceiling, not its
// characters: 34 emoji are 136 bytes. The ceiling is the most any of the four
// costs counted in characters, the 117 of the metadata one, so each would fit
// if characters were counted.
do {
  let o = Outbox.empty();
  let tiny = 117;
  let emoji = "🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝🍝";

  assert addId(o, alice, { note("x", ?"m", null) with metadata = ?[("e", #Text emoji)] }, 0, HOUR, tiny, 0) == null;
  assert addId(o, alice, note(emoji, ?"t", null), 0, HOUR, tiny, 0) == null;
  assert addId(o, alice, { note("x", ?"b", null) with body = ?emoji }, 0, HOUR, tiny, 0) == null;
  assert addId(o, alice, { note("x", ?"u", null) with url = ?emoji }, 0, HOUR, tiny, 0) == null;
  assert addId(o, alice, note("x", ?"x", null), 0, HOUR, tiny, 0) != null
};

// Urgency decides the lane, so a high-urgency notification leads a batch.
do {
  let o = Outbox.empty();
  ignore addId(o, alice, note("campaign", ?"c", ?#veryLow), 0, HOUR, 1_000_000, 0);
  ignore addId(o, alice, note("urgent", ?"u", ?#high), 0, HOUR, 1_000_000, 0);

  let batch = o.take(2);
  assert batch.size() == 2;
  assert batch[0].lane == 0
};

// A refusal parks the entry later in its window, and a second refusal drops
// it along with its content.
do {
  let o = Outbox.empty();
  let id = switch (addId(o, alice, note("x", ?"k", null), 0, 10 * HOUR, 1_000_000, 0)) {
    case (?i) i;
    case null (0 : Nat64)
  };

  let first = o.take(10);
  assert first.size() == 1;
  assert o.park(first[0], 0) == null;

  // Not due yet, so a flush sees nothing.
  o.promote(HOUR);
  assert o.take(10).size() == 0;

  // Due inside its window, so it comes back exactly once.
  o.promote(7 * HOUR);
  let second = o.take(10);
  assert second.size() == 1;
  assert second[0].dueAt < second[0].expiresAt;
  assert o.park(second[0], 7 * HOUR) == ?#dropped;
  switch (o.contentOf(id, 0)) { case null {}; case (?_) assert false };
  assert o.backlog() == 0
};

// Deferral is not a refusal: the entry comes back when II asked for it.
do {
  let o = Outbox.empty();
  ignore addId(o, alice, note("x", ?"k", null), 0, 10 * HOUR, 1_000_000, 0);

  let batch = o.take(10);
  ignore o.defer(batch[0], 2 * HOUR);

  o.promote(HOUR);
  assert o.take(10).size() == 0;
  o.promote(2 * HOUR);
  assert o.take(10).size() == 1
};

// At the ceiling the campaign tail goes and the urgent notification stays.
do {
  let o = Outbox.empty();
  let room = 1_000;

  let campaign = List.empty<Nat64>();
  var i = 0;
  while (i < 20) {
    switch (addId(o, alice, note("campaign", ?("c" # debug_show i), ?#veryLow), 0, HOUR, room, 0)) {
      case (?id) campaign.add(id);
      case null {}
    };
    i += 1
  };
  let urgent = addId(o, alice, note("urgent", ?"u", ?#high), 0, HOUR, room, 0);

  var kept = 0;
  for (id in campaign.values()) {
    if (o.holds(id)) kept += 1
  };
  assert kept < campaign.size();
  assert o.backlog() == kept + 1;

  switch (urgent) {
    case (?id) assert o.holds(id);
    case null assert false
  }
};

/// A notification that costs exactly `bytes` toward the ceiling: its title,
/// its one-byte body, and the fixed cost of 64.
func sized(key : Text, bytes : Nat) : Types.Notification {
  var title = "";
  var size = 65;
  while (size < bytes) {
    title #= "x";
    size += 1
  };
  note(title, ?key, null)
};

// Accepted content is evicted only when nothing else makes room.
do {
  let o = Outbox.empty();
  let room = 156;
  let accepted = id(addId(o, alice, sized("accepted", 90), 0, HOUR, room, 0));
  o.settle(o.take(10)[0]);
  let parked = id(addId(o, alice, sized("parked", 66), 0, HOUR, room, 0));
  assert o.park(o.take(10)[0], 0) == null;

  let added = addId(o, alice, sized("new", 80), 0, HOUR, room, 0);

  assert added != null;
  assert not o.holds(parked);
  assert not o.holds(accepted);
  assert o.bytes == 80
};

// A send that cannot fit evicts nothing: evicting the parked one alone would
// not make room, and the one out with a batch is never evicted.
do {
  let o = Outbox.empty();
  let room = 156;
  ignore addId(o, alice, sized("sending", 90), 0, HOUR, room, 0);
  ignore o.take(10);
  let parked = id(addId(o, alice, sized("parked", 66), 0, HOUR, room, 0));
  assert o.park(o.take(10)[0], 0) == null;

  assert addId(o, alice, sized("new", 80), 0, HOUR, room, 0) == null;

  assert o.holds(parked);
  assert o.bytes == 156
};

// A replacement counts its old size once, and is never its own victim.
do {
  let o = Outbox.empty();
  let room = 132;
  let replaced = id(addId(o, alice, sized("replaced", 66), 0, HOUR, room, 0));
  let other = id(addId(o, alice, sized("other", 66), 0, HOUR, room, 0));

  assert addId(o, alice, sized("replaced", 100), 0, HOUR, room, 0) != null;

  assert not o.holds(other);
  switch (o.contentOf(replaced, 0)) {
    case (?content) assert content.title.size() == 100 - 65;
    case null assert false
  };
  assert o.bytes == 100
};

// A refused replacement leaves the old content and its count as they were.
do {
  let o = Outbox.empty();
  let room = 132;
  let replaced = id(addId(o, alice, sized("replaced", 66), 0, HOUR, room, 0));
  assert o.park(o.take(10)[0], 0) == null;
  ignore addId(o, alice, sized("sending", 66), 0, HOUR, room, 0);
  ignore o.take(10);

  assert addId(o, alice, sized("replaced", 140), 0, HOUR, room, 0) == null;

  switch (o.contentOf(replaced, 0)) {
    case (?content) assert content.title.size() == 66 - 65;
    case null assert false
  };
  assert o.bytes == 132
};

// A notification a channel has shown is evicted only as a last resort, after
// even a more urgent one no channel has shown.
do {
  let o = Outbox.empty();
  let room = 132;
  let shown = id(addId(o, alice, { sized("shown", 66) with urgency = ?#veryLow }, 0, HOUR, room, 0));
  assert o.markReceived(shown, 0);
  let urgent = id(addId(o, alice, { sized("urgent", 66) with urgency = ?#high }, 0, HOUR, room, 0));

  assert addId(o, alice, sized("new", 66), 0, HOUR, room, 0) != null;

  assert o.holds(shown);
  assert not o.holds(urgent)
};

// Every notification not out with a batch has its place in the eviction order,
// at the key its entry gives, and nothing else has one.
func assertEvictionOrderMatches(o : Outbox.State) {
  var placed = 0;
  for (id in o.entries.keys()) {
    if (not o.inFlight.contains(Nat64.compare, id)) placed += 1
  };
  assert o.evictable.size() == placed;
  for (((tier, lane, expiresAt, id), entry) in o.evictable.entries()) {
    assert id == entry.id;
    assert expiresAt == entry.expiresAt;
    assert not o.inFlight.contains(Nat64.compare, id);
    let isLastResort = entry.stage == #accepted or entry.received or entry.opened;
    assert tier == (if isLastResort 1 else 0);
    assert lane == (if isLastResort 0 else entry.lane);
    switch (o.entries.get(Nat64.compare, id)) {
      case (?live) assert live.stage == entry.stage and live.expiresAt == entry.expiresAt;
      case null assert false
    }
  }
};

// The eviction order follows every move.
do {
  let o = Outbox.empty();
  let minute = HOUR / 60;
  func add(key : Text, expiresAt : Int, now : Int) : Nat64 = id(addId(o, alice, note(key, ?key, null), 0, expiresAt, 1_000_000, now));

  let shown = add("shown", HOUR, 0);
  let parked = add("parked", 2 * HOUR, 0);
  let deferred = add("deferred", 2 * HOUR, 0);
  let accepted = add("accepted", HOUR, 0);
  assertEvictionOrderMatches(o);

  let batch = o.take(10);
  assertEvictionOrderMatches(o);
  for (entry in batch.values()) {
    if (entry.id == parked) {
      assert o.park(entry, 0) == null
    } else if (entry.id == deferred) {
      assert o.defer(entry, minute) == null
    } else if (entry.id == accepted) {
      o.settle(entry)
    } else {
      o.requeue(entry, 0)
    }
  };
  assertEvictionOrderMatches(o);

  assert o.markReceived(shown, 0);
  assert o.markOpened(accepted, 0);
  ignore add("parked", 3 * HOUR, minute);
  ignore add("shown", 3 * HOUR, minute);
  ignore add("accepted", 3 * HOUR, minute);
  o.dismiss(alice, "deferred");
  assertEvictionOrderMatches(o);

  o.promote(minute);
  let (live, _) = o.sendable(o.take(10), minute);
  for (entry in live.values()) o.settle(entry);
  assertEvictionOrderMatches(o);

  ignore o.sweep(4 * HOUR);
  assertEvictionOrderMatches(o)
};

// A deferral is not a refusal, so it does not spend the second attempt.
do {
  let o = Outbox.empty();
  ignore addId(o, alice, note("x", ?"k", null), 0, 30 * HOUR, 1_000_000, 0);

  let first = o.take(10);
  ignore o.defer(first[0], 2 * HOUR);
  o.promote(2 * HOUR);

  let deferred = o.take(10);
  assert deferred.size() == 1;
  assert o.park(deferred[0], 2 * HOUR) == null;

  o.promote(30 * HOUR);
  let last = o.take(10);
  assert o.park(last[0], 25 * HOUR) == ?#dropped
};

// Accepted content is there for a pull until the notification expires, and
// gone once nothing can pull it.
do {
  let o = Outbox.empty();
  let id = switch (addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0)) {
    case (?i) i;
    case null (0 : Nat64)
  };

  let batch = o.take(10);
  o.settle(batch[0]);
  assert o.backlog() == 0;

  ignore o.sweep(HOUR - 1);
  assert o.holds(id);

  ignore o.sweep(HOUR);
  assert not o.holds(id)
};

// A dismissed notification not yet sent is deleted, entry and content; an
// expired one counts as a drop.
do {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0));
  o.dismiss(alice, "k");

  assert not o.holds(x);
  switch (o.entryOf(x)) { case null {}; case (?_) assert false };
  assert o.take(10).size() == 0;
  assert o.backlog() == 0;
  assert o.bytes == 0;

  ignore addId(o, alice, note("y", ?"j", null), 0, HOUR, 1_000_000, 0);
  let (none, one) = o.sendable(o.take(10), HOUR);
  assert none.size() == 0;
  assert one.size() == 1;
  assert o.backlog() == 0
};

let MINUTE = 60_000_000_000;

func dismissed(o : Outbox.State, id : Nat64) : Bool = switch (o.contentOf(id, 0)) {
  case (?content) content.dismissed;
  case null false
};

// Dismissed after Internet Identity took it, it stays readable as dismissed for
// the device woken for it, and goes once it expires.
do {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0));
  o.settle(o.take(10)[0]);

  o.dismiss(alice, "k");

  assert o.holds(x);
  assert dismissed(o, x);
  ignore o.sweep(HOUR);
  assert not o.holds(x)
};

// Dismissed while out with a batch, it is accepted as dismissed.
do {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0));
  let batch = o.take(10);

  o.dismiss(alice, "k");
  o.settle(batch[0]);

  assert dismissed(o, x)
};

// Dismissed while out with a batch and then refused, deferred or sent back
// whole, it is deleted, and that is not a delivery failure.
for (answer in ["refused", "deferred", "too many"].values()) {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0));
  let batch = o.take(10);
  o.dismiss(alice, "k");
  assert o.holds(x);

  switch answer {
    case "refused" assert o.park(batch[0], 0) == null;
    case "deferred" assert o.defer(batch[0], MINUTE) == null;
    case _ o.requeue(batch[0], 0)
  };

  assert not o.holds(x);
  assert o.backlog() == 0;
  assert o.bytes == 0
};

// A dismissed parked notification is deleted.
do {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0));
  assert o.park(o.take(10)[0], 0) == null;

  o.dismiss(alice, "k");

  assert not o.holds(x);
  assert o.backlog() == 0;
  assert o.nextDue() == null
};

// Making room loses an accepted notification no channel showed, dismissed or
// not, and the caller counts it; one a channel showed is no loss.
do {
  let o = Outbox.empty();
  let room = 132;
  let unseen = id(addId(o, alice, sized("unseen", 66), 0, HOUR, room, 0));
  o.settle(o.take(10)[0]);
  o.dismiss(alice, "unseen");
  let shown = id(addId(o, alice, sized("shown", 66), 0, 2 * HOUR, room, 0));
  o.settle(o.take(10)[0]);
  assert o.markReceived(shown, 0);

  switch (o.add(alice, sized("new", 66), 0, 3 * HOUR, room, HOUR / 2)) {
    case (?added) {
      assert added.lost.size() == 1;
      assert added.lost[0].id == unseen;
      assert added.lost[0].queuedHour == 0
    };
    case null assert false
  };
  o.settle(o.take(10)[0]);

  switch (o.add(alice, sized("newer", 66), 0, HOUR, room, HOUR / 2)) {
    case (?added) assert added.lost.size() == 0;
    case null assert false
  };
  assert not o.holds(shown)
};

// Making room loses a waiting notification too.
do {
  let o = Outbox.empty();
  let room = 132;
  ignore addId(o, alice, sized("old", 66), 0, HOUR, room, 0);
  ignore addId(o, alice, sized("older", 66), 0, HOUR, room, 0);

  switch (o.add(alice, sized("new", 66), 0, 3 * HOUR, room, 0)) {
    case (?added) assert added.lost.size() == 1;
    case null assert false
  }
};

// A dismissed retry found past its expiry is no drop.
do {
  let o = Outbox.empty();
  ignore addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0);
  assert o.park(o.take(10)[0], 0) == null;
  o.promote(HOUR);
  let retry = o.take(10);
  o.dismiss(alice, "k");

  let (live, expired) = o.sendable(retry, HOUR);

  assert live.size() == 0;
  assert expired.size() == 0
};

// A dismissed notification Internet Identity took is no drop when it expires.
do {
  let o = Outbox.empty();
  ignore addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0);
  o.settle(o.take(10)[0]);
  o.dismiss(alice, "k");

  assert o.sweep(HOUR).size() == 0
};

// A notification dismissed during its second attempt is no drop.
do {
  let o = Outbox.empty();
  ignore addId(o, alice, note("x", ?"k", null), 0, 30 * HOUR, 1_000_000, 0);
  assert o.park(o.take(10)[0], 0) == null;
  o.promote(30 * HOUR - 1);
  let second = o.take(10);

  o.dismiss(alice, "k");

  assert o.park(second[0], 30 * HOUR - 1) == null;
  assert o.backlog() == 0
};

// A resend of a waiting notification updates it in place.
do {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0));

  ignore addId(o, alice, note("y", ?"k", null), 0, 2 * HOUR, 1_000_000, MINUTE);

  assert o.backlog() == 1;
  let batch = o.take(10);
  assert batch.size() == 1;
  assert batch[0].expiresAt == 2 * HOUR;
  assert batch[0].queuedHour == 0;
  switch (o.contentOf(x, 0)) {
    case (?content) assert content.title == "y";
    case null assert false
  }
};

// A resend of a parked notification keeps its retry state.
do {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0));
  assert o.park(o.take(10)[0], 0) == null;

  ignore addId(o, alice, note("y", ?"k", null), 0, HOUR, 1_000_000, MINUTE);

  o.promote(HOUR - 1);
  let second = o.take(10);
  assert second[0].retried;
  assert o.park(second[0], HOUR - 1) == ?#dropped;
  assert not o.holds(x)
};

// A resend during a send is a new send, which the earlier answer does not
// settle.
do {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0));
  let earlier = o.take(10);
  assert o.markReceived(x, 0);

  ignore addId(o, alice, note("y", ?"k", null), 0, 2 * HOUR, 1_000_000, HOUR / 2);
  o.settle(earlier[0]);

  assert o.backlog() == 1;
  let resend = o.take(10);
  assert resend.size() == 1;
  assert not resend[0].received;
  assert not resend[0].retried;
  assert resend[0].expiresAt == 2 * HOUR
};

// A resend after Internet Identity took it is a new send. The original has not
// expired yet, so this replaces a live one.
do {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, 3 * HOUR, 1_000_000, 0));
  o.settle(o.take(10)[0]);
  assert o.markReceived(x, 0);

  ignore addId(o, alice, note("y", ?"k", null), 0, 4 * HOUR, 1_000_000, 2 * HOUR);

  let resend = o.take(10);
  assert resend.size() == 1;
  assert not resend[0].received;
  assert resend[0].queuedHour == 2 * HOUR
};

// Sending again after a dismissal is a live notification.
do {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0));
  o.settle(o.take(10)[0]);
  o.dismiss(alice, "k");

  ignore addId(o, alice, note("y", ?"k", null), 0, HOUR, 1_000_000, 0);

  assert o.holds(x);
  assert not dismissed(o, x)
};

// Nothing refused a deferred notification, so a repeat of its key is given the
// window it asks for rather than being stuck with the first send's.
do {
  let o = Outbox.empty();
  let id = addId(o, alice, note("one", ?"k", null), 0, 2 * MINUTE, 1_000_000, 0);
  let batch = o.take(1);
  assert o.defer(batch[0], MINUTE) == null;

  ignore addId(o, alice, note("two", ?"k", null), 0, 5 * MINUTE, 1_000_000, MINUTE / 2);
  // Due at the retry time.
  assert o.nextDue() == ?MINUTE;

  o.promote(3 * MINUTE);
  let (live, expired) = o.sendable(o.take(1), 3 * MINUTE);
  assert expired.size() == 0;
  assert live.size() == 1;
  switch (o.contentOf(switch id { case (?id) id; case null (0 : Nat64) }, 0)) {
    case (?content) assert content.title == "two";
    case null assert false
  }
};

// A refusal spends the second attempt, so a repeat keeps the window it was
// refused in: a dormant recipient costs an app one round of refusals.
do {
  let o = Outbox.empty();
  ignore addId(o, alice, note("one", ?"k", null), 0, MINUTE, 1_000_000, 0);
  let batch = o.take(1);
  assert o.park(batch[0], 0) == null;

  ignore addId(o, alice, note("two", ?"k", null), 0, 5 * MINUTE, 1_000_000, MINUTE);
  o.promote(MINUTE);

  let (live, expired) = o.sendable(o.take(1), MINUTE + 1);
  assert live.size() == 0;
  assert expired.size() == 1
};

// An empty outbox is nothing to wake for; anything waiting is due now, and a
// deferred notification is due when Internet Identity asked.
do {
  let o = Outbox.empty();
  assert o.nextDue() == null;

  ignore addId(o, alice, note("one", ?"k", null), 0, HOUR, 1_000_000, 0);
  assert o.nextDue() == ?0;

  let batch = o.take(1);
  ignore o.defer(batch[0], 3 * MINUTE);
  assert o.nextDue() == ?(3 * MINUTE)
};

// Who a notification is for, which is what the endpoints Internet Identity
// calls check the signed account against: one key sent to two accounts is two
// notifications, each answerable only to its own.
do {
  let o = Outbox.empty();
  let hers = id(addId(o, alice, note("one", ?"k", null), 0, HOUR, 1_000_000, 0));
  let his = id(addId(o, bob, note("one", ?"k", null), 0, HOUR, 1_000_000, 0));

  assert hers != his;
  switch (o.entryOf(hers)) {
    case (?entry) assert entry.recipient == alice;
    case null assert false
  };
  switch (o.entryOf(his)) {
    case (?entry) assert entry.recipient == bob;
    case null assert false
  };

  // Content and entry go together, so a pull is never left with content it
  // cannot name an account for.
  o.dismiss(alice, "k");
  switch (o.entryOf(hers)) { case null {}; case (?_) assert false };
  assert not o.holds(hers);
  assert o.holds(his)
};

// At the ceiling, waiting and parked entries are shed alike: the lowest lane
// first, and within a lane the soonest to expire first.
do {
  let o = Outbox.empty();
  let size = 66;
  let room = 4 * size;
  func add(key : Text, urgency : { #veryLow; #low; #normal; #high }, expiresAt : Int) : Nat64 = id(addId(o, alice, note("x", ?key, ?urgency), 0, expiresAt, room, 0));

  let parked = add("parked", #veryLow, 2 * HOUR);
  ignore o.defer(o.take(10)[0], HOUR / 60);
  let soonest = add("soonest", #veryLow, HOUR);
  let latest = add("latest", #veryLow, 3 * HOUR);
  let normal = add("normal", #normal, HOUR);

  let shed = List.empty<Nat64>();
  var i = 0;
  while (i < 4) {
    ignore add("urgent-" # debug_show i, #high, HOUR);
    for (candidate in [soonest, parked, latest, normal].values()) {
      if (not o.holds(candidate) and not shed.contains(Nat64.equal, candidate)) shed.add(candidate)
    };
    i += 1
  };

  assert shed.toArray() == [soonest, parked, latest, normal];
  assert o.backlog() == 4
};

// A deferral to or past the expiry drops it now.
do {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0));

  assert o.defer(o.take(1)[0], HOUR) == ?#dropped;

  assert not o.holds(x);
  assert o.backlog() == 0;
  assert o.nextDue() == null
};

// A deferral inside the window waits for the retry time.
do {
  let o = Outbox.empty();
  ignore addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0);

  assert o.defer(o.take(1)[0], HOUR - 1) == null;

  assert o.nextDue() == ?(HOUR - 1)
};

// A receipt during the second attempt settles it as accepted rather than
// dropping it.
do {
  let o = Outbox.empty();
  let notification = id(addId(o, alice, note("x", ?"k", null), 0, 30 * HOUR, 1_000_000, 0));
  assert o.park(o.take(10)[0], 0) == null;
  o.promote(30 * HOUR - 1);
  let second = o.take(10);

  assert o.markReceived(notification, 0);
  assert o.park(second[0], 30 * HOUR - 1) == ?#accepted;

  assert o.holds(notification);
  assert o.backlog() == 0;
  assert o.sweep(30 * HOUR).size() == 0;
  assert not o.holds(notification)
};

// An open during the second attempt is evidence too: settled as accepted, and
// no drop when it expires.
do {
  let o = Outbox.empty();
  let notification = id(addId(o, alice, note("x", ?"k", null), 0, 30 * HOUR, 1_000_000, 0));
  assert o.park(o.take(10)[0], 0) == null;
  o.promote(30 * HOUR - 1);
  let second = o.take(10);

  assert o.markOpened(notification, 0);
  assert o.park(second[0], 30 * HOUR - 1) == ?#accepted;

  assert o.holds(notification);
  assert o.backlog() == 0;
  assert o.sweep(30 * HOUR).size() == 0
};

// A receipt and a dismissal during the final attempt, then a failed reply: the
// notification leaves the backlog once, and is deleted.
do {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, 30 * HOUR, 1_000_000, 0));
  assert o.park(o.take(10)[0], 0) == null;
  o.promote(30 * HOUR - 1);
  let second = o.take(10);
  ignore addId(o, alice, note("other", ?"o", null), 0, 30 * HOUR, 1_000_000, 30 * HOUR - 1);

  assert o.markReceived(x, 0);
  o.dismiss(alice, "k");
  assert o.park(second[0], 30 * HOUR - 1) == null;

  assert o.backlog() == 1;
  assert not o.holds(x)
};

// A number costs the bytes Rust counts for it: little-endian for a `Nat`, two's
// complement for an `Int`, at least one, however large.
do {
  let large = 2 ** (8 * 4_096);

  assert Outbox.natBytes(0) == 1;
  assert Outbox.natBytes(255) == 1;
  assert Outbox.natBytes(256) == 2;
  assert Outbox.natBytes(65_535) == 2;
  assert Outbox.natBytes(65_536) == 3;
  assert Outbox.natBytes(2 ** 64 - 1) == 8;
  assert Outbox.natBytes(2 ** 64) == 9;
  assert Outbox.natBytes(large - 1) == 4_096;
  assert Outbox.natBytes(large) == 4_097;

  assert Outbox.intBytes(0) == 1;
  assert Outbox.intBytes(127) == 1;
  assert Outbox.intBytes(128) == 2;
  assert Outbox.intBytes(-128) == 1;
  assert Outbox.intBytes(-129) == 2;
  assert Outbox.intBytes(32_767) == 2;
  assert Outbox.intBytes(-32_768) == 2;
  assert Outbox.intBytes(2 ** 63 - 1) == 8;
  assert Outbox.intBytes(-(2 ** 63)) == 8;
  assert Outbox.intBytes(2 ** 63) == 9;
  assert Outbox.intBytes(-(2 ** 63) - 1) == 9;
  assert Outbox.intBytes(large / 2 - 1) == 4_096;
  assert Outbox.intBytes(large / 2) == 4_097;
  assert Outbox.intBytes(-(large / 2)) == 4_096;
  assert Outbox.intBytes(-(large / 2) - 1) == 4_097
};

// Past its expiry a notification reads as gone, before any sweep: no content,
// no receipt, no open.
do {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0));
  o.settle(o.take(1)[0]);

  assert o.contentOf(x, HOUR - 1) != null;
  assert o.contentOf(x, HOUR) == null;
  assert not o.markReceived(x, HOUR);
  assert not o.markOpened(x, HOUR)
};

// Accepted content is something to wake for when it expires, to free its room.
do {
  let o = Outbox.empty();
  ignore addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0);
  o.settle(o.take(1)[0]);

  assert o.nextDue() == ?HOUR;

  ignore addId(o, alice, note("y", ?"j", null), 0, 3 * HOUR, 1_000_000, 0);
  assert o.defer(o.take(1)[0], 2 * HOUR) == null;
  assert o.nextDue() == ?HOUR
};

// A dismissed resend of a key Internet Identity has, accepted or in flight,
// keeps its content, marked dismissed, until it expires: a device woken for
// the earlier send may still pull it.
for (earlier in ["accepted", "in flight"].values()) {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0));
  let batch = o.take(10);
  if (earlier == "accepted") o.settle(batch[0]);

  ignore addId(o, alice, note("y", ?"k", null), 0, 2 * HOUR, 1_000_000, MINUTE);
  o.dismiss(alice, "k");

  switch (o.contentOf(x, MINUTE)) {
    case (?content) {
      assert content.title == "y";
      assert content.dismissed
    };
    case null assert false
  };
  assert o.backlog() == 0;
  assert o.take(10).size() == 0;
  assert o.sweep(2 * HOUR).size() == 0;
  assert not o.holds(x)
};

// A dismissed resend refused after an earlier delivery keeps its content too.
do {
  let o = Outbox.empty();
  let x = id(addId(o, alice, note("x", ?"k", null), 0, HOUR, 1_000_000, 0));
  o.settle(o.take(10)[0]);
  ignore addId(o, alice, note("y", ?"k", null), 0, 2 * HOUR, 1_000_000, MINUTE);
  let resend = o.take(10);

  o.dismiss(alice, "k");
  assert o.park(resend[0], MINUTE) == null;

  assert dismissed(o, x);
  assert o.backlog() == 0
};

// The next expiry is the soonest accepted one alone.
do {
  let o = Outbox.empty();
  ignore addId(o, alice, note("x", ?"waiting", null), 0, HOUR, 1_000_000, 0);
  assert o.nextExpiry() == null;

  ignore addId(o, alice, note("x", ?"late", null), 0, 3 * HOUR, 1_000_000, 0);
  ignore addId(o, alice, note("x", ?"soon", null), 0, 2 * HOUR, 1_000_000, 0);
  for (entry in o.take(10).values()) {
    if (entry.expiresAt > HOUR) o.settle(entry) else o.requeue(entry, 0)
  };

  assert o.nextExpiry() == ?(2 * HOUR);
  assert o.nextDue() == ?0
};

/// Sends as the library does: a resend of one not yet with Internet Identity
/// is due no later than it was, and a delay never postpones it.
func sendHeld(o : Outbox.State, title : Text, delay : Nat, now : Int) : Nat64 {
  let pending = o.pendingDueAt(Ids.keyed(alice, "k"));
  let added = id(addId(o, alice, note(title, ?"k", null), 0, HOUR, 1_000_000, now));
  switch pending {
    case (?pendingDueAt) o.reschedule(added, Int.min(pendingDueAt, now + delay), now);
    case null if (delay > 0) o.reschedule(added, now + delay, now)
  };
  added
};

let SECOND = 1_000_000_000;

// A delayed notification is held until its time, then goes out.
do {
  let o = Outbox.empty();
  ignore sendHeld(o, "one", 30 * SECOND, 0);

  assert o.nextDue() == ?(30 * SECOND);
  o.promote(30 * SECOND - 1);
  assert o.take(10).size() == 0;
  o.promote(30 * SECOND);
  assert o.take(10).size() == 1
};

// A resend without a delay sends a held one now, with the new content.
do {
  let o = Outbox.empty();
  let held = sendHeld(o, "one", 30 * SECOND, 0);
  ignore sendHeld(o, "two", 0, SECOND);

  assert o.nextDue() == ?0;
  assert o.take(10).size() == 1;
  switch (o.contentOf(held, SECOND)) {
    case (?content) assert content.title == "two";
    case null assert false
  }
};

// A resend with a shorter delay sends a held one sooner.
do {
  let o = Outbox.empty();
  ignore sendHeld(o, "one", 30 * SECOND, 0);
  ignore sendHeld(o, "two", 5 * SECOND, SECOND);

  assert o.nextDue() == ?(6 * SECOND);
  o.promote(6 * SECOND);
  assert o.take(10).size() == 1
};

// A resend with a longer delay does not postpone a held one.
do {
  let o = Outbox.empty();
  ignore sendHeld(o, "one", 30 * SECOND, 0);
  ignore sendHeld(o, "two", 30 * SECOND, 20 * SECOND);

  assert o.nextDue() == ?(30 * SECOND);
  o.promote(30 * SECOND);
  assert o.take(10).size() == 1
};

// Dismissing a held notification deletes it, entry and content.
do {
  let o = Outbox.empty();
  let held = sendHeld(o, "one", 30 * SECOND, 0);

  o.dismiss(alice, "k");

  assert o.contentOf(held, 0) == null;
  assert o.backlog() == 0;
  assert o.nextDue() == null
}
